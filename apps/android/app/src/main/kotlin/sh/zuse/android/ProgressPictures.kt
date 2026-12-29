package sh.zuse.android

import android.content.Context
import android.graphics.Bitmap
import android.graphics.RectF
import android.text.format.DateFormat
import java.util.Date
import kotlin.math.max
import kotlin.math.min
import sh.zuse.android.WidgetSheet.Align
import sh.zuse.android.WidgetSheet.Companion.CITRON
import sh.zuse.android.WidgetSheet.Companion.GREEN
import sh.zuse.android.WidgetSheet.Companion.INK
import sh.zuse.android.WidgetSheet.Companion.ORANGE
import sh.zuse.android.WidgetSheet.Companion.QUIET
import sh.zuse.android.WidgetSheet.Companion.RED
import sh.zuse.android.WidgetSheet.Companion.TEXT
import sh.zuse.core.ProgressChat
import sh.zuse.core.ProgressPicture
import sh.zuse.core.ProgressRun
import sh.zuse.core.ProgressState
import sh.zuse.core.ProgressStep

/** A strip of a widget: a picture, what it says and the chat it opens. */
internal class ProgressPart(
    val picture: Bitmap,
    val spoken: String,
    val chat: ProgressChat?,
    val clock: Clock? = null,
) {
    /** A clock that runs on its own over the picture; [x] is its right end, or its left at the foot. */
    class Clock(val since: Long, val x: Float, val y: Float, val size: Float, val color: Int, val atFoot: Boolean)
}

/** Running chats as pictures, for a place of a certain size. Every measure is in dp. */
internal class ProgressPictures(
    private val context: Context,
    private val picture: ProgressPicture,
    /** Set when the news is too old to call anything running now. */
    private val asOf: Long?,
    private val now: Long,
) {
    private val first = picture.chats.firstOrNull()

    /** What to put below each other, [GAP] apart, in a place inside the widget's margin. */
    fun parts(width: Float, height: Float): List<ProgressPart> {
        val first = first ?: return emptyList()
        return when {
            width < SMALL && height >= 100 -> listOf(tile(first, width, height))
            height >= 250 -> board(first, width, height)
            picture.chats.size == 1 && picture.more == 0 && height >= 92 -> listOf(alone(first, width, height))
            else -> {
                val fit = ((height + GAP) / (LANE + GAP)).toInt().coerceIn(1, picture.chats.size)
                lanes(picture.chats.take(fit), width, min(72f, (height + GAP) / fit - GAP))
            }
        }
    }

    private fun part(
        width: Float,
        height: Float,
        chat: ProgressChat,
        clock: ProgressPart.Clock? = null,
        spoken: String = chat.spoken,
        draw: WidgetSheet.() -> Unit,
    ) = ProgressPart(WidgetSheet.picture(context, width, height, draw), spoken, chat, clock)

    // What it says

    private val ProgressState.color: Int
        get() =
            when (this) {
                ProgressState.Waiting -> ORANGE
                ProgressState.Failed -> RED
                ProgressState.Working, ProgressState.Done -> CITRON
            }

    /** What a person has to know, in a word or two. */
    private val ProgressState.word: String
        get() =
            when (this) {
                ProgressState.Waiting -> "Needs you"
                ProgressState.Failed -> "Failed"
                ProgressState.Working -> "Working"
                ProgressState.Done -> "Finished"
            }

    /** What is done is solid, the step it is at is dotted. Null while it works without a plan. */
    private val ProgressChat.fill: Fill?
        get() {
            val run = plannedRun
            if (run == null || state == ProgressState.Done)
                return if (state == ProgressState.Working) null else Fill(state.color, 1f)
            val step = 1f / run.steps
            // Nobody knows whether it is still at that step.
            return Fill(state.color, run.done * step, if (asOf == null) step else 0f)
        }

    /** The wave of work nobody can say the length of. */
    private val wave: Fill
        get() = if (asOf == null) Fill.endless(CITRON) else Fill(CITRON, 0f)

    private val ProgressChat.plannedRun: ProgressRun?
        get() = run?.takeIf { it.steps > 0 }

    private val ProgressChat.start: Long
        get() = run?.began ?: since

    private val ProgressChat.icon: Int
        get() = run?.let { providerLogo(it.agent) } ?: R.drawable.provider_zuse

    private val ProgressChat.ticks: Boolean
        get() = state.live && asOf == null

    /** How long a run took, or when it was last heard of. Null while a clock runs. */
    private val ProgressChat.time: String?
        get() =
            when {
                state.live && asOf != null -> "at " + DateFormat.getTimeFormat(context).format(Date(asOf))
                state.live -> null
                else -> max(0, (since - start) / 1000).let { "${it / 60}:${(it % 60).toString().padStart(2, '0')}" }
            }

    /** The room a clock takes, for as long as this picture stands. */
    private fun WidgetSheet.clockWidth(chat: ProgressChat, size: Float) =
        width(chat.time ?: if (now - chat.start < 50 * 60_000) "00:00" else "0:00:00", size)

    // The parts

    /** Chats on one line each, which fill up as they get on. */
    private fun lanes(chats: List<ProgressChat>, width: Float, height: Float): List<ProgressPart> {
        val more = picture.running - picture.chats.takeWhile { it != chats.last() }.count { it.state.live } -
            (if (chats.last().state.live) 1 else 0)
        return chats.map { chat ->
            val rest = if (chat == chats.last() && more > 0) more else 0
            val fill = chat.fill
            val end = if (rest > 0) width - 46 else width
            val ticks = chat.ticks && chat.state == ProgressState.Working && chat.count == null
            part(
                width,
                height,
                chat,
                if (ticks) ProgressPart.Clock(chat.start, end - 14, height / 2, 14f, TEXT, atFoot = false) else null,
                if (rest > 0) "${chat.spoken}, and $rest more running" else chat.spoken,
            ) {
                tile(RectF(0f, 0f, end, height), fill) { color ->
                    val line = height / 2 + 5
                    icon(chat.icon, 14f, height / 2 - 9, 18f, if (fill == null) CITRON else color)
                    val word =
                        when {
                            chat.state != ProgressState.Working -> chat.state.word
                            asOf == null && chat.count != null -> chat.count
                            else -> chat.time
                        }
                    val right =
                        if (word == null) end - 14 - clockWidth(chat, 14f)
                        else text(word, end - 14, line, 14f, color, align = Align.Right).left
                    text(chat.name, 41f, line, 16f, color, most = max(0f, right - 8 - 41))
                }
                if (rest > 0)
                    tile(RectF(end + GAP, 0f, width, height)) { color ->
                        val half = width("+$rest", 14f) / 2
                        text("+$rest", (end + GAP + width) / 2 - half, height / 2 + 5, 14f, color)
                    }
            }
        }
    }

    private fun WidgetSheet.heading(chat: ProgressChat, x: Float, y: Float, end: Float) {
        icon(chat.icon, x, y - 9, 18f, TEXT)
        text(chat.name, x + 27, y + 5.5f, 16f, TEXT, most = max(0f, end - x - 27))
    }

    /** "4 of 7" with a large 4, on [baseline]. */
    private fun WidgetSheet.count(run: ProgressRun, x: Float, baseline: Float, size: Float, color: Int) {
        val end = text("${run.done}", x, baseline, size, color, tight = true).right
        text("of ${run.steps}", end + 5, baseline, max(15f, size * .24f), color)
    }

    /** One chat with all the room: how far it is, what it is at and the lines it changed. */
    private fun alone(chat: ProgressChat, width: Float, height: Float): ProgressPart {
        if (chat.state == ProgressState.Done) return finished(chat, width, height)
        val clock =
            if (chat.ticks) ProgressPart.Clock(chat.start, width - 6, 14f, 13f, QUIET, atFoot = false) else null
        return part(width, height, chat, clock) {
            chat.time?.let { text(it, width - 6, 18.5f, 13f, QUIET, 500, Align.Right) }
            heading(chat, 6f, 14f, width - 14 - clockWidth(chat, 13f))
            val box = RectF(0f, 32f, width, height - 28)
            val run = chat.plannedRun
            val number = (box.height() * .45f).coerceIn(40f, 72f)
            if (run != null) tile(box, chat.fill, 14f) { count(run, 12f, box.centerY() + number * .36f, number, it) }
            else tile(RectF(0f, box.centerY() - 9, width, box.centerY() + 9), chat.fill ?: wave, 5f)
            val lines = lines(chat.run, width - 6, height - 7)
            text(
                chat.line, 6f, height - 7, 13f,
                if (chat.state == ProgressState.Working) QUIET else chat.state.color, 500,
                most = max(0f, lines - 14),
            )
        }
    }

    /** Lines added and removed; returns where they start. */
    private fun WidgetSheet.lines(run: ProgressRun?, right: Float, baseline: Float): Float {
        if (run == null || run.added + run.removed == 0) return right
        val removed = text("−${run.removed}", right, baseline, 13f, RED, 500, Align.Right).left
        return text("+${run.added}", removed - 7, baseline, 13f, GREEN, 500, Align.Right).left
    }

    private fun finished(chat: ProgressChat, width: Float, height: Float) =
        part(width, height, chat) {
            tile(RectF(0f, 0f, width, height), chat.fill) { color ->
                val middle = height / 2
                check(15f, middle - 20, 16f, color)
                text(chat.name, 39f, middle - 6, 18f, color, most = width - 54)
                val steps = chat.plannedRun?.let { "All ${it.steps} steps in" } ?: "Finished in"
                text("$steps ${chat.time}", 15f, middle + 18, 14f, 0xC0141413.toInt(), 500, most = width - 30)
            }
        }

    /** The chat that matters most, filling a small widget from its foot. */
    private fun tile(chat: ProgressChat, width: Float, height: Float): ProgressPart {
        val run = chat.plannedRun
        val waves = run == null && chat.state == ProgressState.Working
        val clock =
            if (waves && chat.ticks) ProgressPart.Clock(chat.start, 16f, height - 40, 32f, TEXT, atFoot = true) else null
        return part(width, height, chat, clock) {
            tile(RectF(0f, 0f, width, height), chat.fill, 22f, upwards = true) { color ->
                paragraph(chat.name, 16f, 15f, width - 32, 2, 14f, color)
                if (run != null) count(run, 14f, height - 42, 60f, color)
                else if (waves) chat.time?.let { text(it, 16f, height - 42, 24f, color, most = width - 32) }
                text(chat.line, 16f, height - 18, 13f, color, most = width - 32)
            }
            if (waves) tile(RectF(16f, height - 98, width - 16, height - 80), wave, 5f)
        }
    }

    /** A large widget: the chat that matters most in full, over the others or its steps. */
    private fun board(chat: ProgressChat, width: Float, height: Float): List<ProgressPart> {
        val others = picture.chats.drop(1)
        val lanes = others.size * (LANE + 2 + GAP)
        val spare = height - lanes - HEADING - HERO - GAP - FACTS
        val plan = chat.plan
        val most = min(plan.size, if (others.isEmpty()) 5 else 3)
        // Its steps take what they need, and how far it is gets the rest.
        val listed = if (others.size > 1) 0 else min(most, ((spare - GAP) / STEP).toInt().coerceAtLeast(0))
        val row = if (listed == 0) 0f else min(30f, (spare - GAP) / listed)
        val hero = HERO + min(if (listed == 0) spare else spare - GAP - row * listed, if (listed == 0) 90f else 30f)
        return buildList {
            add(main(chat, width, HEADING + hero + GAP + FACTS))
            if (others.isNotEmpty()) addAll(lanes(others, width, LANE + 2))
            if (listed > 0) add(steps(chat, plan, listed, width, row))
        }
    }

    private fun main(chat: ProgressChat, width: Float, height: Float): ProgressPart {
        val third = (width - 2 * GAP) / 3
        val facts = height - FACTS
        val clock =
            if (chat.ticks) ProgressPart.Clock(chat.start, 12f, height - 6, 17f, TEXT, atFoot = true) else null
        return part(width, height, chat, clock) {
            heading(chat, 11f, 17f, width - 11)
            val box = RectF(0f, HEADING, width, facts - GAP)
            val run = chat.plannedRun
            tile(box, chat.fill, 18f) { color ->
                if (run != null) count(run, 13f, box.bottom - 17, 72f, color)
                else text(chat.line, 15f, box.bottom - 20, 24f, color, most = width - 30)
            }
            if (chat.fill == null) tile(RectF(15f, box.top + 16, width - 15, box.top + 34), wave, 5f)
            val names = listOf("Time", "Lines", "Files")
            names.forEachIndexed { at, name ->
                val left = at * (third + GAP)
                tile(RectF(left, facts, left + third, height), radius = 14f) {
                    text(name, left + 12, facts + 19, 12f, QUIET, 500)
                    when (at) {
                        0 -> chat.time?.let { text(it, left + 12, height - 11, 17f, TEXT, most = third - 20) }
                        1 -> {
                            val added = chat.run?.added ?: 0
                            val removed = chat.run?.removed ?: 0
                            val end = text("+$added", left + 12, height - 11, 17f, if (added > 0) GREEN else TEXT).right
                            if (removed > 0)
                                text("−$removed", end + 5, height - 11, 17f, RED, most = left + third - 6 - end)
                        }
                        else -> text("${chat.run?.files ?: 0}", left + 12, height - 11, 17f, TEXT)
                    }
                }
            }
        }
    }

    /** The one it is at, with what came before and what comes next. */
    private fun steps(chat: ProgressChat, plan: List<ProgressStep>, most: Int, width: Float, row: Float): ProgressPart {
        val done = plan.count { it.place == ProgressStep.Place.Done }
        val shown = plan.drop((done - most / 2).coerceIn(0, plan.size - most)).take(most)
        val spoken = shown.joinToString(", ") { if (it.place == ProgressStep.Place.Done) "${it.name} done" else it.name }
        return part(width, row * most, chat, spoken = spoken) {
            shown.forEachIndexed { at, step ->
                val y = row * at + row / 2
                val here = step.place == ProgressStep.Place.Now
                mark(step.place == ProgressStep.Place.Done, here, 12f, y - 7.5f)
                text(
                    step.name, 37f, y + 5, 14f, if (here) TEXT else QUIET, if (here) 600 else 400,
                    most = width - 49,
                )
            }
        }
    }

    companion object {
        const val GAP = 6f
        /** Narrower than this, a widget has room for one chat. */
        const val SMALL = 200f
        private const val LANE = 36f
        private const val HEADING = 36f
        private const val HERO = 78f
        private const val FACTS = 52f
        private const val STEP = 20f

        /** A tile with a sentence, where there is no chat to show. */
        fun message(context: Context, text: String, width: Float, height: Float): ProgressPart {
            val picture =
                WidgetSheet.picture(context, width, height) {
                    val lines = if (height < 60) 1 else 3
                    val narrow = width < SMALL && height >= 100
                    if (narrow) {
                        icon(R.drawable.provider_zuse, 16f, 16f, 20f, TEXT)
                        paragraph(text, 16f, height - 52, width - 32, lines, 15f, TEXT)
                    } else {
                        icon(R.drawable.provider_zuse, 14f, height / 2 - 10, 20f, TEXT)
                        text(text, 44f, height / 2 + 5.5f, 16f, TEXT, most = width - 58)
                    }
                }
            return ProgressPart(picture, text, null)
        }
    }
}
