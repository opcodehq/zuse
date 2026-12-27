package sh.zuse.android

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import sh.zuse.core.*

/** A computer whose usage counts; [client] is null while it isn't connected. */
data class UsageComputer(
    val id: String,
    val name: String,
    val state: ComputerState,
    val client: RpcClient?,
)

/**
 * Recorded usage. Agents keep their records on the computer they ran on, so every connected computer
 * is asked for its own and the answers are added up as they arrive; one that is off or slow never
 * holds back the others.
 */
class UsageStore(private val scope: CoroutineScope) {
    private data class Key(val period: UsagePeriod, val computer: String)

    private data class Total(val computers: List<String>, val report: UsageReport)

    var period by mutableStateOf(UsagePeriod.Week)
    var measure by mutableStateOf(UsageMeasure.Cost)
    /** The one computer shown; null for all of them. */
    var picked by mutableStateOf<String?>(null)

    private val answers = mutableStateMapOf<Key, JsonElement>()
    private val reports = mutableStateMapOf<Key, UsageReport>()
    private val problems = mutableStateMapOf<Key, String>()
    private val asking = mutableStateMapOf<Key, Job>()
    /** Sums by period and picked computer. */
    private val totals = mutableStateMapOf<Pair<UsagePeriod, String?>, Total>()
    private var totalProblem by mutableStateOf<String?>(null)

    fun report(computer: UsageComputer): UsageReport? = reports[Key(period, computer.id)]

    fun problem(computer: UsageComputer): String? = problems[Key(period, computer.id)]

    fun loading(computer: UsageComputer): Boolean = Key(period, computer.id) in asking

    /** Those the totals are for. One that was removed can't stay picked. */
    fun shown(computers: List<UsageComputer>): List<UsageComputer> =
        computers.filter { it.id == picked }.ifEmpty { computers }

    /** The computers in the total: shown ones that have answered. */
    fun counted(computers: List<UsageComputer>): List<UsageComputer> =
        shown(computers).filter { report(it) != null }

    /**
     * The shown computers added up. While more answers arrive, the last sum of the same choice
     * stays up.
     */
    fun total(computers: List<UsageComputer>): UsageReport? {
        val counted = counted(computers)
        if (counted.size == 1) return report(counted.first())
        val ids = shown(computers).map { it.id }
        return totals[period to picked]?.takeIf { ids.containsAll(it.computers) }?.report
    }

    fun totalProblem(): String? = totalProblem

    /**
     * Asks the connected computers. [again] also asks those that answered before, keeping what they
     * said on screen; [fresh] has them read their records anew.
     */
    fun load(computers: List<UsageComputer>, again: Boolean, fresh: Boolean = false) {
        computers.forEach { computer ->
            val client = computer.client ?: return@forEach
            val key = Key(period, computer.id)
            if (key in asking || (!again && key in answers)) return@forEach
            asking[key] =
                scope.launch {
                    try {
                        val answer =
                            client.call("UsageOverview", key.period.request(Instant.now(), ZoneId.systemDefault(), fresh))
                        accept(key, answer)
                    } catch (error: CancellationException) {
                        throw error
                    } catch (error: Exception) {
                        problems[key] =
                            if (missing(error)) "Update Zuse on it to count its usage"
                            else error.message ?: "Its usage could not be read"
                    } finally {
                        asking.remove(key)
                    }
                }
        }
    }

    /** Sample answers for the debug preview. */
    internal suspend fun showSamples() {
        for (period in UsagePeriod.entries) for (computer in UsageSamples.computers.filter { it.state == ComputerState.Connected })
            accept(Key(period, computer.id), UsageSamples.report(computer.id, period))
    }

    private suspend fun accept(key: Key, answer: JsonElement) {
        val report = UsageReport.merged(listOf(key.computer to answer))
        answers[key] = answer
        reports[key] = report
        problems.remove(key)
    }

    /** Adds up what the shown computers have answered; run again whenever [counted] changes. */
    suspend fun addUp(computers: List<UsageComputer>) {
        val choice = period to picked
        val ids = counted(computers).map { it.id }
        val read = ids.mapNotNull { id -> answers[Key(choice.first, id)]?.let { id to it } }
        if (read.size < 2) return
        try {
            totals[choice] = Total(ids, UsageReport.merged(read))
            totalProblem = null
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            totalProblem = error.message
        }
    }

    private companion object {
        fun missing(error: Exception): Boolean {
            val text = error.message.orEmpty().lowercase()
            return listOf("unknown method", "method not found", "unknownmethod", "methodnotfound").any { it in text }
        }
    }
}

/** Tokens and estimated cost over every connected computer, or one of them. */
@Composable
internal fun UsagePage(workspace: WorkspaceViewModel) {
    val store = workspace.usage
    val computers = workspace.usageComputers
    LaunchedEffect(store.period) { store.load(computers, again = true) }
    // A computer that connects while the page is open is asked then.
    LaunchedEffect(computers.map { it.id to it.client }) { store.load(computers, again = false) }
    val counted = store.counted(computers)
    LaunchedEffect(store.period, store.picked, counted.map { it.id to store.report(it) }) { store.addUp(computers) }

    if (computers.isEmpty()) {
        HelpText("Usage is recorded on your computers. Add one to see it here.")
        return
    }
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Choices(UsagePeriod.entries, store.period, { "${it.days}d" }, { it.title }) { store.period = it }
        Choices(UsageMeasure.entries, store.measure, { it.title }, { it.title }) { store.measure = it }
    }
    val total = store.total(computers)
    val shown = store.shown(computers)
    if (total == null) {
        val waiting = shown.any { store.loading(it) || (it.state == ComputerState.Connecting && store.problem(it) == null) }
        Group {
            Row(
                Modifier.fillMaxWidth().heightIn(min = 120.dp).padding(16.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (waiting || counted.isNotEmpty() && store.totalProblem() == null) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                    HelpText("Reading usage…")
                } else
                    HelpText(
                        store.totalProblem()
                            ?: if (shown.any { store.problem(it) != null }) "Usage could not be read."
                            else "Connect a computer to see its usage."
                    )
            }
        }
    } else TotalCard(store, total, shown.size, counted.size) { store.load(computers, again = true, fresh = true) }

    if (computers.size > 1 || total == null) ComputerRows(store, computers)
    if (total != null && total.summary.tokens > 0) {
        Breakdown("Agents", store.measure, total.agents, total.summary) { ProviderMark(it.key, 18.dp) }
        Breakdown("Models", store.measure, total.models, total.summary)
        Breakdown("Projects", store.measure, total.projects, total.summary)
        SectionHeader("Tokens")
        Group {
            GroupedRow("Input", value = UsageFormat.tokens(total.summary.input))
            GroupedRow("Output", value = UsageFormat.tokens(total.summary.output))
            GroupedRow("Cache read", value = UsageFormat.tokens(total.summary.cacheRead))
            GroupedRow("Cache write", value = UsageFormat.tokens(total.summary.cacheWrite))
            if (total.summary.reasoning > 0) GroupedRow("Reasoning", value = UsageFormat.tokens(total.summary.reasoning))
        }
        Text(
            "Cost is estimated at published model rates. Your actual bill may differ.",
            Modifier.padding(horizontal = 4.dp),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** A few options in one joined control. */
@Composable
private fun <T> Choices(options: List<T>, selected: T, label: (T) -> String, spoken: (T) -> String, choose: (T) -> Unit) {
    JoinedButtons {
        options.forEachIndexed { index, option ->
            val joined =
                when (index) {
                    0 -> Joined.Start
                    options.lastIndex -> Joined.End
                    else -> Joined.Middle
                }
            val chosen = option == selected
            Box(
                Modifier.height(36.dp)
                    .clip(joined.shape)
                    .background(if (chosen) sendFill else chromeFill)
                    .selectable(chosen, role = androidx.compose.ui.semantics.Role.RadioButton) { choose(option) }
                    .semantics { contentDescription = spoken(option) }
                    .padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    label(option),
                    Modifier.clearAndSetSemantics {},
                    style = MaterialTheme.typography.labelLarge,
                    color = if (chosen) androidx.compose.ui.graphics.Color.White else MaterialTheme.colorScheme.onSurface,
                )
            }
        }
    }
}

private val dayFormat = DateTimeFormatter.ofPattern("MMM d", Locale.getDefault())

/** The headline number, what it covers and the days it is made of. */
@Composable
private fun TotalCard(store: UsageStore, total: UsageReport, shown: Int, counted: Int, refresh: () -> Unit) {
    val measure = store.measure
    val zone = ZoneId.systemDefault()
    val days = remember(total, store.period) { total.days(store.period, Instant.now(), zone) }
    var day by remember(store.period) { mutableStateOf<LocalDate?>(null) }
    val chosen = days.firstOrNull { it.date == day }
    val summary = total.summary
    Group {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Row(verticalAlignment = Alignment.Top) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        chosen?.date?.format(dayFormat)
                            ?: if (measure == UsageMeasure.Cost) "Estimated cost" else "Tokens",
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        chosen?.let(measure::text) ?: measure.text(summary),
                        style = MaterialTheme.typography.headlineMedium.copy(fontSize = 32.sp, lineHeight = 38.sp),
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                    )
                    val change =
                        total.previous?.let {
                            UsageFormat.change(measure.amount(summary), measure.amount(it), store.period)
                        }
                    val sessions = if (total.sessions == 1L) "1 session" else "${total.sessions} sessions"
                    val coverage = if (shown > 1) "$counted of $shown computers" else null
                    val unpriced =
                        "Some models have no price".takeIf {
                            measure == UsageMeasure.Cost && summary.costStatus == UsageSummary.CostStatus.Partial
                        }
                    Text(
                        listOfNotNull(change, sessions, coverage, unpriced).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                RoundIconButton(ZuseIcons.Refresh, "Refresh usage", refresh, size = 32.dp)
            }
            if (summary.tokens == 0L) HelpText("No usage in the last ${store.period.title}.")
            else DayBars(days, measure, day) { day = if (it == day) null else it }
        }
    }
}

/** One bar a day. Tap one, or slide along, to read it. */
@Composable
private fun DayBars(days: List<UsageDay>, measure: UsageMeasure, chosen: LocalDate?, choose: (LocalDate) -> Unit) {
    val amounts = days.map { it.summary?.let(measure::amount) ?: 0.0 }
    val most = amounts.max()
    val busiest = days[amounts.indexOf(most)]
    val fill = brandFill
    val base = MaterialTheme.colorScheme.onSurface.copy(alpha = .12f)
    val current by rememberUpdatedState(choose)
    val selected by rememberUpdatedState(chosen)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Canvas(
            Modifier.fillMaxWidth()
                .height(132.dp)
                .semantics {
                    contentDescription =
                        "${measure.title} for each of ${days.size} days. Most on ${busiest.date.format(dayFormat)}, ${measure.text(busiest)}."
                }
                .pointerInput(days) {
                    detectTapGestures { current(days[(it.x / size.width * days.size).toInt().coerceIn(days.indices)].date) }
                }
                .pointerInput(days) {
                    detectHorizontalDragGestures { change, _ ->
                        change.consume()
                        val at = days[(change.position.x / size.width * days.size).toInt().coerceIn(days.indices)].date
                        if (at != selected) current(at)
                    }
                }
        ) {
            val slot = size.width / days.size
            val gap = minOf(2.dp.toPx(), slot * .3f)
            val width = minOf(slot - gap, 28.dp.toPx())
            val round = CornerRadius(minOf(4.dp.toPx(), width / 2))
            val floor = 1.dp.toPx()
            drawRect(base, Offset(0f, size.height - floor), Size(size.width, floor))
            amounts.forEachIndexed { index, amount ->
                if (amount <= 0 || most <= 0) return@forEachIndexed
                val height = maxOf(2.dp.toPx(), (amount / most * (size.height - floor)).toFloat())
                val left = slot * index + (slot - width) / 2
                val bar =
                    RoundRect(
                        Rect(left, size.height - floor - height, left + width, size.height - floor),
                        topLeft = round,
                        topRight = round,
                    )
                val quiet = chosen != null && days[index].date != chosen
                drawPath(Path().apply { addRoundRect(bar) }, fill, alpha = if (quiet) .35f else 1f)
            }
        }
        Row(Modifier.fillMaxWidth().clearAndSetSemantics {}, horizontalArrangement = Arrangement.SpaceBetween) {
            listOf(days.first().date.format(dayFormat), "Today").forEach {
                Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

/** Each computer's share, and the choice of showing one alone. */
@Composable
private fun ComputerRows(store: UsageStore, computers: List<UsageComputer>) {
    SectionHeader("Computers")
    Group {
        if (computers.size > 1)
            GroupedRow("All computers", ZuseIcons.Monitor, selected = store.shown(computers).size > 1) { store.picked = null }
        computers.forEach { computer ->
            val report = store.report(computer)
            val problem = store.problem(computer)
            GroupedRow(
                computer.name,
                ZuseIcons.Laptop,
                subtitle =
                    when {
                        computer.client != null || computer.state == ComputerState.Connected -> problem
                        computer.state == ComputerState.Connecting -> "Connecting…"
                        else -> if (report == null) "Offline, not counted" else "Offline, last known usage"
                    },
                value = report?.let { store.measure.text(it.summary) },
                selected = computers.size > 1 && store.picked == computer.id,
                busy = store.loading(computer) && report == null,
                onClick = if (computers.size > 1) ({ store.picked = computer.id }) else null,
            )
        }
    }
}

/** The biggest of a kind, each with its share of the total. */
@Composable
private fun Breakdown(
    title: String,
    measure: UsageMeasure,
    groups: List<UsageGroup>,
    total: UsageSummary,
    mark: (@Composable (UsageGroup) -> Unit)? = null,
) {
    if (groups.isEmpty()) return
    var all by remember { mutableStateOf(false) }
    val ranked = remember(groups, measure) { measure.ranked(groups) }
    val whole = measure.amount(total)
    SectionHeader(title)
    Group {
        ranked.take(if (all) ranked.size else 5).forEach { group ->
            val share = if (whole > 0) (measure.amount(group.summary) / whole).toFloat() else 0f
            Column(
                Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}.padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                    mark?.invoke(group)
                    Text(
                        group.label,
                        Modifier.weight(1f),
                        style = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp),
                        maxLines = 1,
                        overflow = TextOverflow.MiddleEllipsis,
                    )
                    Text(
                        measure.text(group.summary),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Box(
                    Modifier.fillMaxWidth()
                        .height(4.dp)
                        .clip(RoundedCornerShape(2.dp))
                        .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .08f))
                ) {
                    Box(
                        Modifier.fillMaxWidth(share.coerceIn(0f, 1f))
                            .fillMaxHeight()
                            .clip(RoundedCornerShape(2.dp))
                            .background(brandFill)
                    )
                }
            }
        }
        if (ranked.size > 5)
            GroupedRow(if (all) "Show fewer" else "Show all ${ranked.size}", accent = true) { all = !all }
    }
}
