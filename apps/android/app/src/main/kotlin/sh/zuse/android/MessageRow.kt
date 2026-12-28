package sh.zuse.android

import android.text.method.LinkMovementMethod
import android.widget.TextView
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import io.noties.markwon.AbstractMarkwonPlugin
import io.noties.markwon.Markwon
import io.noties.markwon.core.MarkwonTheme
import io.noties.markwon.ext.latex.JLatexMathPlugin
import io.noties.markwon.ext.strikethrough.StrikethroughPlugin
import io.noties.markwon.ext.tables.TablePlugin
import io.noties.markwon.image.AsyncDrawableScheduler
import io.noties.markwon.inlineparser.MarkwonInlineParserPlugin
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import sh.zuse.core.*

/** Markdown parses off the UI thread; TextViews and lazy rows are reused by message identity. */
private val equationExecutor =
    java.util.concurrent.Executors.newFixedThreadPool(2) { task ->
        Thread(task, "zuse-math").apply { isDaemon = true }
    }

/** Parsed blocks by source text, so a streaming reply and unchanged rows don't parse again. */
private val markdownBlocks =
    object : android.util.LruCache<String, List<MarkdownBlock>>(256) {
        override fun create(key: String): List<MarkdownBlock> = MarkdownBlock.parse(key)
    }

/**
 * Markdown as native blocks: prose, code, diagrams and the files an agent cites. [reply] sets an
 * agent's answer a little larger; [tail] draws only about that many characters from the end.
 */
@Composable
internal fun Markdown(text: String, reply: Boolean = false, tail: Int? = null) {
    val blocks = remember(text, tail) {
        val all = markdownBlocks.get(text)
        if (tail != null) MarkdownBlock.tail(all, tail) else all
    }
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        blocks.forEachIndexed { index, block ->
            val language = block.language
            when {
                block.diagram -> DiagramView(block.content)
                block.citation -> FileCitation(block.content)
                language != null -> CodeBlock(block.content, language)
                else ->
                    Box(Modifier.padding(top = if (block.startsWithHeading && index > 0) 8.dp else 0.dp)) {
                        NativeMarkdown(block.content, reply)
                    }
            }
        }
    }
}

/** A file the agent pointed to, opening a preview beside the chat. */
@Composable
private fun FileCitation(path: String) {
    val panes = LocalChatPanes.current
    val name = ToolPresentation.fileName(path)
    Surface(
        onClick = { panes?.open(ChatPaneKind.File, path, name) },
        enabled = panes != null,
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceContainer,
        modifier = Modifier.fillMaxWidth().semantics {
            contentDescription = "Open $name"
        },
    ) {
        Row(
            Modifier.padding(12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                ZuseIcons.Document,
                null,
                Modifier.size(18.dp),
                tint = MaterialTheme.colorScheme.primary,
            )
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(name, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                Text(
                    path,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.MiddleEllipsis,
                )
            }
            if (panes != null)
                Icon(
                    ZuseIcons.ArrowUpRight,
                    null,
                    Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
        }
    }
}

@Composable
private fun CodeBlock(content: String, language: String) {
    val clipboard = LocalClipboardManager.current
    Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
        Column(Modifier.fillMaxWidth()) {
            Row(
                Modifier.fillMaxWidth().height(32.dp).padding(start = 12.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    language.uppercase(),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    onClick = { clipboard.setText(AnnotatedString(content)) },
                    modifier = Modifier.size(32.dp),
                ) {
                    Icon(
                        ZuseIcons.Copy,
                        "Copy code block",
                        Modifier.size(14.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            SelectionContainer {
                Text(
                    content,
                    Modifier.horizontalScroll(rememberScrollState())
                        .padding(start = 12.dp, end = 12.dp, bottom = 12.dp, top = 4.dp),
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                )
            }
        }
    }
}

@Composable
private fun NativeMarkdown(text: String, reply: Boolean = false) {
    val context = LocalContext.current
    val foreground = MaterialTheme.colorScheme.onSurface.toArgb()
    val linkColor = MaterialTheme.colorScheme.primary.toArgb()
    val mathEnabled = text.length <= 32 * 1024 && text.contains("$$")
    val density = LocalDensity.current
    val textPixels = with(density) { (if (reply) 16.sp else 15.sp).toPx() }
    val linePixels = with(density) { (if (reply) 24.sp else 22.sp).toPx().toInt() }
    val codePixels = with(density) { 13.sp.toPx().toInt() }
    val card = MaterialTheme.colorScheme.surfaceContainer.toArgb()
    val muted = MaterialTheme.colorScheme.onSurfaceVariant.toArgb()
    val hairline = MaterialTheme.colorScheme.outlineVariant.toArgb()
    // Pull request links open in the app where something handles them; others open as usual.
    val openPullRequest by rememberUpdatedState(LocalPullRequestOpener.current)
    val renderer =
        remember(
            context,
            foreground,
            textPixels,
            codePixels,
            card,
            muted,
            hairline,
            linkColor,
            mathEnabled,
        ) {
            Markwon.builder(context)
                .usePlugin(
                    object : AbstractMarkwonPlugin() {
                        override fun configureConfiguration(
                            builder: io.noties.markwon.MarkwonConfiguration.Builder
                        ) {
                            builder.linkResolver { view, link ->
                                val pull = PullRequestLink.parse(link)
                                val open = openPullRequest
                                if (pull != null && open != null) open(pull)
                                else io.noties.markwon.LinkResolverDef().resolve(view, link)
                            }
                        }

                        override fun configureTheme(builder: MarkwonTheme.Builder) {
                            builder
                                .headingTextSizeMultipliers(
                                    // Sized for a chat column rather than a document page.
                                    floatArrayOf(1.25f, 1.15f, 1.06f, 1f, 1f, .94f)
                                )
                                .headingBreakHeight(0)
                                .headingTypeface(
                                    android.graphics.Typeface.create(
                                        android.graphics.Typeface.DEFAULT,
                                        500,
                                        false,
                                    )
                                )
                                .bulletWidth(with(density) { 5.dp.roundToPx() })
                                .listItemColor(muted)
                                .blockMargin(with(density) { 12.dp.roundToPx() })
                                .codeTypeface(android.graphics.Typeface.MONOSPACE)
                                .codeTextSize(codePixels)
                                .codeBlockTextSize(codePixels)
                                .codeBackgroundColor(card)
                                .codeBlockBackgroundColor(card)
                                .codeBlockMargin(with(density) { 12.dp.roundToPx() })
                                .linkColor(linkColor)
                                .isLinkUnderlined(true)
                                .thematicBreakColor(hairline)
                                .thematicBreakHeight(1)
                                .blockQuoteColor(hairline)
                                .blockQuoteWidth(with(density) { 3.dp.roundToPx() })
                        }
                    }
                )
                .apply {
                    if (mathEnabled) {
                        usePlugin(MarkwonInlineParserPlugin.create())
                        usePlugin(
                            JLatexMathPlugin.create(textPixels) { builder ->
                                builder.inlinesEnabled(true).executorService(equationExecutor)
                                builder.theme().textColor(foreground)
                            }
                        )
                    }
                }
                .usePlugin(TablePlugin.create(context))
                .usePlugin(StrikethroughPlugin.create())
                .build()
        }
    val parsed by
        produceState<CharSequence>(text, text, renderer) {
            value = withContext(Dispatchers.Default) { renderer.toMarkdown(text) }
        }
    val color = MaterialTheme.colorScheme.onSurface.toArgb()
    AndroidView(
        factory = {
            TextView(it).apply {
                textSize = 15f
                setTextIsSelectable(true)
                movementMethod = LinkMovementMethod.getInstance()
            }
        },
        update = { view ->
            view.setTextColor(color)
            view.setLinkTextColor(linkColor)
            view.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, textPixels)
            view.setLineHeight(linePixels)
            if (view.text != parsed)
                renderer.setParsedMarkdown(view, android.text.SpannableStringBuilder(parsed))
        },
        onRelease = { view -> AsyncDrawableScheduler.unschedule(view) },
        modifier = Modifier.fillMaxWidth(),
    )
}

/** An event between messages: a hairline with what changed and a quiet note under it. */
@Composable
private fun NoticeDivider(title: String, detail: String?) {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 4.dp).semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        HorizontalDivider(Modifier.weight(1f), color = MaterialTheme.colorScheme.outlineVariant)
        Column(
            Modifier.weight(3f, fill = false),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                title,
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.Medium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = androidx.compose.ui.text.style.TextAlign.Center,
            )
            if (detail != null)
                Text(
                    detail,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .7f),
                    textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                )
        }
        HorizontalDivider(Modifier.weight(1f), color = MaterialTheme.colorScheme.outlineVariant)
    }
}

/** Something the agent ran into: a soft red card you can select and copy from. */
@Composable
private fun ErrorNotice(title: String) {
    val error = MaterialTheme.colorScheme.error
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = error.copy(alpha = .07f),
        modifier = Modifier.fillMaxWidth().semantics(mergeDescendants = true) {
            contentDescription = "Error, $title"
        },
    ) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(9.dp),
        ) {
            Icon(ZuseIcons.AlertCircle, null, Modifier.padding(top = 2.dp).size(14.dp), tint = error)
            SelectionContainer {
                Text(
                    title,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

/** A quiet line with an icon, for small events and meters. */
@Composable
private fun QuietLabel(icon: ImageVector, text: String) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
        modifier = Modifier.semantics(mergeDescendants = true) {},
    ) {
        Icon(icon, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            text,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** A labelled meter: context used, or a usage limit. */
@Composable
private fun Meter(label: String, fraction: Float, detail: String? = null) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Text(label, style = MaterialTheme.typography.bodySmall)
        LinearProgressIndicator(
            progress = { fraction.coerceIn(0f, 1f) },
            modifier = Modifier.fillMaxWidth().height(4.dp),
            trackColor = MaterialTheme.colorScheme.surfaceContainerHighest,
            drawStopIndicator = {},
        )
        if (detail != null)
            Text(
                detail,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
    }
}

/** A row that opens onto more: the whole line is the toggle, as on desktop. */
@Composable
private fun Disclosure(
    key: String,
    label: @Composable RowScope.() -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    var open by rememberSaveable(key) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth()
                .heightIn(min = 32.dp)
                .clickable { open = !open }
                .semantics { stateDescription = if (open) "Expanded" else "Collapsed" },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            content = label,
        )
        if (open)
            Column(
                Modifier.padding(start = 22.dp, bottom = 4.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
                content = content,
            )
    }
}

@Composable
private fun Monospace(text: String) {
    SelectionContainer {
        Text(
            text,
            style = MaterialTheme.typography.bodySmall,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(vertical = 4.dp),
        )
    }
}

/** Above the bubble of a message an Intern, its thread or another chat sent: who that was. */
@Composable
fun SenderName(name: String) {
    Text(
        name,
        Modifier.padding(end = 4.dp, bottom = 2.dp),
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
}

/** An activity notice: one quiet line instead of a message. */
@Composable
fun ReportLine(text: String) {
    Text(
        text,
        Modifier.fillMaxWidth().padding(vertical = 4.dp),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** What you sent: your words in a bubble, its files above it. Long pastes fold. */
@Composable
private fun UserMessage(message: Message, onAttachment: (JsonElement) -> Unit) {
    val user = remember(message) { TranscriptTimeline.userText(message) }
    user.report?.let {
        ReportLine(it)
        return
    }
    val folds = user.text.length > 900 || user.text.count { it == '\n' } > 14
    var showsAll by rememberSaveable(message.id) { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().padding(start = 48.dp, top = 12.dp),
        horizontalAlignment = Alignment.End,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        user.sender?.let { SenderName(it) }
        if (user.attachments.isNotEmpty())
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                user.attachments.forEach { attachment ->
                    AssistChip(
                        onClick = { onAttachment(attachment.reference) },
                        label = {
                            Text(
                                attachment.name,
                                maxLines = 1,
                                overflow = TextOverflow.MiddleEllipsis,
                                modifier = Modifier.widthIn(max = 180.dp),
                            )
                        },
                        leadingIcon = {
                            Icon(
                                if (attachment.isImage) ZuseIcons.Gallery
                                else ZuseIcons.Document,
                                null,
                                Modifier.size(16.dp),
                            )
                        },
                    )
                }
            }
        if (user.text.isNotEmpty())
            Surface(
                shape = RoundedCornerShape(18.dp),
                color = userMessageFill,
                contentColor = MaterialTheme.colorScheme.onSurface,
            ) {
                Column(
                    Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    SelectionContainer {
                        Text(
                            user.text,
                            style = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, lineHeight = 22.sp),
                            maxLines = if (folds && !showsAll) 12 else Int.MAX_VALUE,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if (folds)
                        Text(
                            if (showsAll) "Show less" else "Show more",
                            Modifier.clickable { showsAll = !showsAll },
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurface.copy(alpha = .8f),
                        )
                }
            }
    }
}

/** One quiet line under a message you sent. */
@Composable
fun MessageNote(text: String) {
    Text(
        text,
        Modifier.fillMaxWidth().padding(start = 48.dp, end = 4.dp),
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = androidx.compose.ui.text.style.TextAlign.End,
    )
}

/** How many of a count, with thousands separated. */
private fun count(value: Long?) = java.text.NumberFormat.getIntegerInstance().format(value ?: 0)

@Composable
fun MessageRow(
    message: Message,
    onAttachment: (JsonElement) -> Unit = {},
    responded: Boolean = false,
    onRespond: (suspend (String) -> Unit)? = null,
    uiDraft: Map<String, JsonElement> = emptyMap(),
    onUiDraftChange: ((String, JsonElement) -> Unit)? = null,
    /** What goes under a message you sent. */
    below: (@Composable () -> Unit)? = null,
) {
    val content = message.content
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        when {
            message.kind == "ui_spec" || message.kind == "uiBlock" -> {
                val spec = content.text("spec").orEmpty()
                val widget = remember(spec) { AgentWidget.card(spec) }
                if (widget != null) AgentWidgetCard(widget)
                else UiSpecView(spec, responded, onRespond, savedDraft = uiDraft, onDraftChange = onUiDraftChange)
            }
            TranscriptTimeline.startsTurn(message) -> {
                UserMessage(message, onAttachment)
                below?.invoke()
            }
            message.kind == "error" ->
                ErrorNotice(content.text("message") ?: content.text("text") ?: "The agent ran into an error.")
            message.kind == "interrupted" -> QuietLabel(ZuseIcons.Stop, "Stopped")
            message.kind == "model_switch" ->
                NoticeDivider(
                    "Switched to ${content.text("toModel") ?: "another model"}",
                    if (content.text("context") == "preserved") "Context preserved"
                    else "Context handed off",
                )
            message.kind == "agentContext" ->
                NoticeDivider(
                    "Switched from ${AgentLabel.label(content.field("previousAgent"))} to " +
                        AgentLabel.label(content.field("agent")),
                    "Context handed off",
                )
            message.kind == "fork" -> NoticeDivider("Forked from", content.text("sourceTitle"))
            message.kind == "visual" ->
                Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
                    Row(
                        Modifier.fillMaxWidth().padding(12.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(ZuseIcons.MagicStick3, null, tint = muted)
                        Column {
                            Text(content.text("title") ?: "Visual", style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                            Text(
                                "Open this chat on your computer to see the visual.",
                                style = MaterialTheme.typography.bodySmall,
                                color = muted,
                            )
                        }
                    }
                }
            message.kind == "subagent_summary" ->
                Disclosure(message.id, {
                    Icon(ZuseIcons.SummaryAgents, null, Modifier.size(16.dp), tint = muted)
                    Text(content.text("agentName") ?: "Agent summary", style = MaterialTheme.typography.bodyMedium)
                }) {
                    Markdown(content.text("summary").orEmpty())
                }
            message.kind == "subagent_progress" ->
                Column {
                    QuietLabel(ZuseIcons.SummaryAgents, "Agent · ${content.text("status") ?: "Working"}")
                    Text(
                        "${count(content.long("turns"))} turns · ${count(content.long("toolCalls"))} tool calls · ${count(content.long("tokens"))} tokens",
                        style = MaterialTheme.typography.labelSmall,
                        color = muted,
                        modifier = Modifier.padding(start = 21.dp),
                    )
                }
            message.kind == "usage" ->
                Disclosure(message.id, {
                    Text(
                        "Usage · ${content.text("model") ?: "Model"}",
                        style = MaterialTheme.typography.bodySmall,
                        color = muted,
                    )
                }) {
                    listOf(
                            "Input tokens" to "inputTokens",
                            "Output tokens" to "outputTokens",
                            "Cached input" to "cacheReadTokens",
                            "Cache created" to "cacheCreationTokens",
                        )
                        .forEach { (label, key) ->
                            Row(Modifier.fillMaxWidth()) {
                                Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = muted)
                                Text(count(content.long(key)), style = MaterialTheme.typography.bodySmall, color = muted)
                            }
                        }
                }
            message.kind == "context_usage" -> {
                val used = content.long("usedTokens")
                val total = content.long("windowTokens")
                if (used != null && total != null && total > 0)
                    Meter("Context · ${count(used)} / ${count(total)} tokens", used.toFloat() / total)
                else QuietLabel(ZuseIcons.Analytics, "Context usage unavailable")
            }
            message.kind == "context_compaction" ->
                QuietLabel(ZuseIcons.FoldVertical, "Context compaction · ${content.text("status") ?: "completed"}")
            message.kind == "usage_limit" -> {
                val percent = content.long("usedPercent")
                val reset = content.text("resetsAt")?.let { "Resets $it" }
                if (percent != null)
                    Meter(content.text("label") ?: "Usage limit", percent.coerceIn(0, 100) / 100f, "$percent% used" + (reset?.let { " · $it" } ?: ""))
                else {
                    Text(content.text("label") ?: "Usage limit", style = MaterialTheme.typography.bodySmall)
                    if (reset != null) Text(reset, style = MaterialTheme.typography.labelSmall, color = muted)
                }
            }
            message.kind == "user_question" ->
                content.array("questions").forEach { question ->
                    QuietLabel(ZuseIcons.StatusQuestion, question.text("question") ?: "Agent question")
                    question.array("options").forEach { option ->
                        Text(
                            "• " + ((option as? JsonPrimitive)?.contentOrNull ?: option.text("label").orEmpty()),
                            style = MaterialTheme.typography.bodySmall,
                            color = muted,
                            modifier = Modifier.padding(start = 21.dp),
                        )
                    }
                }
            message.kind == "user_question_answer" -> {
                QuietLabel(
                    ZuseIcons.CheckCircle,
                    content.text("resolution")?.let { "Question $it" } ?: "Answers submitted",
                )
                content.array("answers").forEach { answer ->
                    val other = answer.text("other")
                    Text(
                        if (!other.isNullOrEmpty()) other
                        else
                            "Selected options: " +
                                answer.array("selected").mapNotNull { (it as? JsonPrimitive)?.intOrNull?.plus(1) }.joinToString(", "),
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(start = 21.dp),
                    )
                }
            }
            message.kind in listOf("reasoning", "thinking") ->
                Disclosure(message.id, {
                    Icon(ZuseIcons.Brain, null, Modifier.size(16.dp), tint = muted)
                    Text("Reasoning", style = MaterialTheme.typography.bodyMedium, color = muted)
                }) {
                    if (content.flag("redacted"))
                        Text("Reasoning is private.", style = MaterialTheme.typography.bodySmall, color = muted)
                    else Markdown(message.text)
                }
            message.kind == "tool_use" ->
                Disclosure(message.id, {
                    Icon(ZuseIcons.Terminal, null, Modifier.size(16.dp), tint = muted)
                    Text(content.text("tool") ?: "Tool", style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
                    val input = content.field("input")
                    Text(
                        input.text("command") ?: input.text("file_path") ?: input.text("path") ?: input.text("description").orEmpty(),
                        style = MaterialTheme.typography.bodySmall,
                        color = muted,
                        maxLines = 1,
                        overflow = TextOverflow.MiddleEllipsis,
                    )
                }) {
                    val plan = content.field("input").text("plan")
                    if (plan != null) Markdown(plan) else Monospace(message.text)
                }
            message.kind == "tool_result" -> {
                val failed = content.flag("isError")
                Disclosure(message.id, {
                    Icon(
                        if (failed) ZuseIcons.DangerTriangle else ZuseIcons.CheckCircle,
                        null,
                        Modifier.size(14.dp),
                        tint = if (failed) MaterialTheme.colorScheme.error else muted,
                    )
                    Text(
                        if (failed) "Tool failed" else "Completed",
                        style = MaterialTheme.typography.labelMedium,
                        color = if (failed) MaterialTheme.colorScheme.error else muted,
                    )
                }) {
                    Monospace(message.text)
                }
            }
            TranscriptTimeline.isProse(message) -> Markdown(message.text, reply = true)
            message.kind == "text" || message.kind == "assistant" -> Markdown(message.text)
            else ->
                Disclosure(message.id, {
                    Text(
                        message.kind.replace('_', ' ').replaceFirstChar(Char::uppercaseChar),
                        style = MaterialTheme.typography.bodySmall,
                        color = muted,
                    )
                }) {
                    Monospace(message.text)
                }
        }
    }
}

@Composable
fun InteractionBar(workspace: WorkspaceViewModel) {
    val interaction = workspace.interactions.firstOrNull() ?: return
    val id = interaction.text("id") ?: return
    val expired =
        interaction.text("recoveryState") == "expired" ||
            interaction.field("request").text("recoveryState") == "expired"
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier.fillMaxWidth().heightIn(max = 280.dp).padding(horizontal = 12.dp),
        shape = RoundedCornerShape(12.dp),
    ) {
        Column(Modifier.padding(12.dp).verticalScroll(rememberScrollState())) {
            when (interaction.text("_tag")) {
                "Permission" -> {
                    Text("Permission needed", style = MaterialTheme.typography.labelLarge)
                    val request = interaction.field("request")
                    Text(
                        request.text("description")
                            ?: request.text("toolName")
                            ?: request.toString(),
                        style = MaterialTheme.typography.bodySmall,
                        maxLines = 5,
                    )
                    JoinedButtons(Modifier.padding(top = 6.dp)) {
                        JoinedButton("Deny", Joined.Start, { workspace.permission(id, false) }, enabled = !expired && workspace.synced)
                        JoinedButton(
                            "Allow once",
                            Joined.End,
                            { workspace.permission(id, true) },
                            tone = ButtonTone.Primary,
                            enabled = !expired && workspace.synced,
                        )
                    }
                }
                "Plan" -> {
                    Text("Review the proposed plan", style = MaterialTheme.typography.labelLarge)
                    JoinedButtons(Modifier.padding(top = 6.dp)) {
                        JoinedButton("Cancel", Joined.Start, { workspace.plan(id, "cancelled") }, enabled = !expired && workspace.synced)
                        JoinedButton(
                            "Approve",
                            Joined.End,
                            { workspace.plan(id, "approved") },
                            tone = ButtonTone.Primary,
                            enabled = !expired && workspace.synced,
                        )
                    }
                }
                "Question" -> {
                    val selected = remember(id) { mutableStateMapOf<Int, Set<Int>>() }
                    val other = remember(id) { mutableStateMapOf<Int, String>() }
                    val questions = interaction.array("questions")
                    questions.forEachIndexed { index, question ->
                        Text(
                            question.text("question") ?: "Question",
                            style = MaterialTheme.typography.labelLarge,
                        )
                        question.array("options").forEachIndexed { optionIndex, option ->
                            val label =
                                (option as? JsonPrimitive)?.contentOrNull ?: return@forEachIndexed
                            FilterChip(
                                selected = optionIndex in selected[index].orEmpty(),
                                onClick = {
                                    val current = selected[index].orEmpty()
                                    selected[index] =
                                        if (optionIndex in current) current - optionIndex
                                        else if (question.flag("multiSelect")) current + optionIndex
                                        else setOf(optionIndex)
                                },
                                label = { Text(label) },
                                enabled = !expired && workspace.synced,
                            )
                        }
                        CompactField("Other answer", other[index].orEmpty(), { other[index] = it })
                    }
                    TextButton(
                        onClick = {
                            workspace.answer(
                                id,
                                JsonArray(
                                    questions.indices.map { index ->
                                        // What was typed is the answer, whatever was tapped; a
                                        // choose-all question has both.
                                        val typed = other[index]?.trim().orEmpty()
                                        val both = typed.isEmpty() || questions[index].flag("multiSelect")
                                        obj(
                                            "questionIndex" to index.json(),
                                            "selected" to
                                                JsonArray(
                                                    selected[index].orEmpty().sorted().filter { both }.map {
                                                        it.json()
                                                    }
                                                ),
                                            "other" to typed.takeIf { it.isNotEmpty() }?.json(),
                                        )
                                    }
                                ),
                            )
                        },
                        enabled =
                            !expired &&
                                workspace.synced &&
                                questions.indices.all {
                                    selected[it].orEmpty().isNotEmpty() ||
                                        other[it]?.isNotBlank() == true
                                },
                    ) {
                        Text("Submit answers")
                    }
                }
            }
            if (expired)
                Text(
                    "This request expired. Reconnect to refresh.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
        }
    }
}
