@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.CornerSize
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.semantics.*
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog

/*
 * The grouped, sheet-first look the iOS app uses: sheets with a title and a round close button,
 * rows gathered into soft rounded groups, and small centred confirmations. Screens build from these
 * rather than from Material's dialogs and dropdowns.
 */

/** The sheet's own fill; groups sit on it a shade darker (light) or lighter (dark). */
val groupedBackground: Color
    @Composable get() = if (isZuseDarkTheme()) Color(0xFF161616) else Color(0xFFF7F7F5)

val groupFill: Color
    @Composable get() = MaterialTheme.colorScheme.onSurface.copy(alpha = if (isZuseDarkTheme()) .07f else .05f)

/** Quiet round fills for header buttons and close buttons. */
val chromeFill: Color
    @Composable get() = MaterialTheme.colorScheme.onSurface.copy(alpha = if (isZuseDarkTheme()) .10f else .06f)

/** Frosted-glass fill and specular top rim for floating bars and pills, with no drop shadow. */
@Composable
fun Modifier.glassSurface(shape: Shape = CircleShape): Modifier {
    val dark = isZuseDarkTheme()
    val fill =
        Brush.verticalGradient(
            if (dark) listOf(Color(0xFF2C2C2E).copy(alpha = .82f), Color(0xFF1A1A1C).copy(alpha = .74f))
            else listOf(Color.White.copy(alpha = .90f), Color(0xFFF2F2F0).copy(alpha = .76f))
        )
    val rim =
        Brush.verticalGradient(
            if (dark) listOf(Color.White.copy(alpha = .22f), Color.White.copy(alpha = .06f))
            else listOf(Color.White, Color.Black.copy(alpha = .10f))
        )
    return clip(shape).background(fill).border(1.dp, rim, shape)
}

/** Selected glass lens inside a [glassSurface] bar. */
@Composable
fun Modifier.glassLens(shape: Shape = CircleShape): Modifier {
    val dark = isZuseDarkTheme()
    val fill =
        Brush.verticalGradient(
            if (dark) listOf(Color.White.copy(alpha = .16f), Color.White.copy(alpha = .09f))
            else listOf(Color.Black.copy(alpha = .075f), Color.Black.copy(alpha = .045f))
        )
    val rim =
        Brush.verticalGradient(
            if (dark) listOf(Color.White.copy(alpha = .22f), Color.Transparent)
            else listOf(Color.White.copy(alpha = .85f), Color.Black.copy(alpha = .04f))
        )
    return clip(shape).background(fill).border(.75.dp, rim, shape)
}

val destructive: Color
    @Composable get() = if (isZuseDarkTheme()) Color(0xFFFF6B5E) else Color(0xFFD93B2E)

/** Filled destructive buttons: deep enough for white text in both modes. */
private val destructiveFill = Color(0xFFD7372B)

private val groupShape = RoundedCornerShape(14.dp)

/** A round, quietly filled icon button: sheet close buttons and the chat header. */
@Composable
fun RoundIconButton(
    icon: ImageVector,
    label: String,
    onClick: () -> Unit,
    enabled: Boolean = true,
    modifier: Modifier = Modifier,
    size: androidx.compose.ui.unit.Dp = 38.dp,
) {
    Box(
        modifier
            .size(44.dp)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.size(size).clip(CircleShape).background(chromeFill),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                icon,
                null,
                Modifier.size(18.dp),
                tint = MaterialTheme.colorScheme.onSurface.copy(alpha = if (enabled) .85f else .35f),
            )
        }
    }
}

/** Where a button sits in a joined set, which decides which of its corners are round. */
enum class Joined {
    Start,
    Middle,
    End,
    Alone;

    /** Round where the set ends, nearly square where two buttons meet. */
    val shape: Shape
        get() {
            val round = CornerSize(50)
            val inner = CornerSize(5.dp)
            val start = if (this == End || this == Middle) inner else round
            val end = if (this == Start || this == Middle) inner else round
            return RoundedCornerShape(topStart = start, topEnd = end, bottomEnd = end, bottomStart = start)
        }
}

/**
 * Two actions side by side, read as one control split down the middle: a hair apart, round on the
 * outside. Every pair of buttons or icons in the app sits in one of these, marked [Joined.Start] and
 * [Joined.End].
 */
@Composable
fun JoinedButtons(modifier: Modifier = Modifier, content: @Composable RowScope.() -> Unit) {
    Row(
        modifier,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

/** An icon button in a header's [JoinedButtons]. */
@Composable
fun JoinedIconButton(
    icon: ImageVector,
    label: String,
    joined: Joined,
    onClick: () -> Unit,
    enabled: Boolean = true,
) {
    Box(
        Modifier.size(width = 42.dp, height = 38.dp)
            .clip(joined.shape)
            .background(chromeFill)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            icon,
            null,
            Modifier.size(19.dp),
            tint = MaterialTheme.colorScheme.onSurface.copy(alpha = if (enabled) .85f else .35f),
        )
    }
}

enum class ButtonTone {
    Quiet,
    Primary,
    Destructive,
}

/** A text button in [JoinedButtons], or a standalone pill when [joined] is [Joined.Alone]. */
@Composable
fun JoinedButton(
    label: String,
    joined: Joined,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    tone: ButtonTone = ButtonTone.Quiet,
    enabled: Boolean = true,
    busy: Boolean = false,
    icon: ImageVector? = null,
) {
    val fill =
        when (tone) {
            ButtonTone.Quiet -> chromeFill
            ButtonTone.Primary -> sendFill
            ButtonTone.Destructive -> destructiveFill
        }
    val text = if (tone == ButtonTone.Quiet) MaterialTheme.colorScheme.onSurface else Color.White
    val faded = !enabled && !busy
    val contentColor = if (faded) text.copy(alpha = .5f) else text
    Box(
        modifier
            .heightIn(min = 44.dp)
            .clip(joined.shape)
            .background(if (faded) fill.copy(alpha = fill.alpha * .45f) else fill)
            .clickable(enabled = enabled && !busy, role = Role.Button, onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = text)
        else
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (icon != null) Icon(icon, null, Modifier.size(17.dp), tint = contentColor)
                Text(
                    label,
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = contentColor,
                    textAlign = TextAlign.Center,
                )
            }
    }
}

/**
 * A bottom sheet in the grouped style: a handle, a title with a round close button, and scrolling
 * content on the grouped background. Put [GroupedSection]s inside.
 */
@Composable
fun ZuseSheet(
    title: String,
    onDismiss: () -> Unit,
    expand: Boolean = false,
    content: @Composable ColumnScope.() -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = expand),
        containerColor = groupedBackground,
        contentColor = MaterialTheme.colorScheme.onSurface,
        dragHandle = { SheetHandle() },
        contentWindowInsets = { WindowInsets(0) },
    ) {
        Row(
            Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                title,
                Modifier.weight(1f).semantics { heading() },
                style = MaterialTheme.typography.titleMedium.copy(fontSize = 18.sp, fontWeight = FontWeight.SemiBold),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            RoundIconButton(ZuseIcons.Close, "Close", onDismiss, size = 32.dp)
        }
        Column(
            Modifier.fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(top = 4.dp, bottom = 16.dp)
                .navigationBarsPadding()
                .imePadding(),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            content = content,
        )
    }
}

/**
 * The rows of a group: each one sits on its own fill with a small gap to the next, and only the
 * group's outer corners are rounded. The fill is painted here, so a row never draws its own, and
 * nothing needs a divider.
 */
@Composable
fun GroupedRows(content: @Composable () -> Unit) {
    val fill = groupFill
    val bands = remember { mutableStateOf(emptyList<Pair<Int, Int>>()) }
    Layout(
        content,
        Modifier.fillMaxWidth()
            .clip(groupShape)
            .semantics { isTraversalGroup = true }
            .drawBehind {
                bands.value.forEach { (top, height) ->
                    drawRect(fill, Offset(0f, top.toFloat()), Size(size.width, height.toFloat()))
                }
            },
    ) { measurables, constraints ->
        val gap = 2.dp.roundToPx()
        val rows = measurables.map { it.measure(constraints.copy(minHeight = 0, minWidth = 0, maxHeight = Constraints.Infinity)) }
        var y = 0
        // A collapsed row takes no gap either.
        val placed =
            rows.map { row ->
                if (row.height > 0 && y > 0) y += gap
                (y to row.height).also { y += row.height }
            }
        layout(constraints.maxWidth, y) {
            bands.value = placed
            rows.forEachIndexed { index, row -> row.placeRelative(0, placed[index].first) }
        }
    }
}

/** A rounded group of rows, with an optional small header above it and footer below. */
@Composable
fun GroupedSection(
    header: String? = null,
    footer: String? = null,
    content: @Composable () -> Unit,
) {
    Column(Modifier.fillMaxWidth()) {
        if (header != null)
            Text(
                header,
                Modifier.padding(start = 16.dp, bottom = 6.dp).semantics { heading() },
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        GroupedRows(content)
        if (footer != null)
            Text(
                footer,
                Modifier.padding(start = 16.dp, end = 16.dp, top = 6.dp),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
    }
}

/** A setting that is on or off, inside a [Group]. */
@Composable
fun SwitchSetting(title: String, checked: Boolean, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .toggleable(checked, enabled = enabled, role = Role.Switch, onValueChange = onChange)
            .heightIn(min = 56.dp)
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            title,
            Modifier.weight(1f).alpha(if (enabled) 1f else 0.5f),
            style = MaterialTheme.typography.bodyLarge,
        )
        Switch(
            checked = checked,
            onCheckedChange = null,
            enabled = enabled,
            colors = SwitchDefaults.colors(checkedTrackColor = brandFill),
        )
    }
}

/** One row in a [GroupedSection]: icon, title, then a value, a count, a check or a chevron. */
@Composable
fun GroupedRow(
    title: String,
    icon: ImageVector? = null,
    subtitle: String? = null,
    value: String? = null,
    chevron: Boolean = false,
    selected: Boolean = false,
    destructive: Boolean = false,
    enabled: Boolean = true,
    busy: Boolean = false,
    accent: Boolean = false,
    onClick: (() -> Unit)? = null,
) {
    val red = sh.zuse.android.destructive
    val tint =
        when {
            !enabled -> MaterialTheme.colorScheme.onSurface.copy(alpha = .35f)
            destructive -> red
            accent -> MaterialTheme.colorScheme.primary
            else -> MaterialTheme.colorScheme.onSurface
        }
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .then(
                if (onClick != null) Modifier.clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                else Modifier
            )
            .padding(horizontal = 16.dp, vertical = 10.dp)
            .semantics(mergeDescendants = true) {
                if (selected) this.selected = true
                if (value != null) stateDescription = value
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (icon != null)
            Box(Modifier.size(22.dp), contentAlignment = Alignment.Center) {
                if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                else
                    Icon(
                        icon,
                        null,
                        Modifier.size(19.dp),
                        tint = if (destructive || !enabled || accent) tint else tint.copy(alpha = .75f),
                    )
            }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Text(
                title,
                style = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, lineHeight = 21.sp),
                color = tint,
                maxLines = if (subtitle != null) 2 else 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle != null)
                Text(
                    subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
        }
        if (value != null)
            Text(
                value,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 160.dp),
            )
        if (selected)
            Icon(ZuseIcons.Check, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
        if (chevron)
            Icon(
                ZuseIcons.AltArrowRight,
                null,
                Modifier.size(20.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
            )
    }
}

/** The search pill at the top of a picker sheet. */
@Composable
fun SheetSearchField(value: String, onChange: (String) -> Unit, placeholder: String = "Search") =
    GroupedField(value, onChange, placeholder, ZuseIcons.Magnifer)

/** A one-line field on the group fill, for searching a sheet or naming something in a dialog. */
@Composable
fun GroupedField(value: String, onChange: (String) -> Unit, placeholder: String, icon: ImageVector? = null) {
    val style =
        MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, color = MaterialTheme.colorScheme.onSurface)
    BasicTextField(
        value,
        onChange,
        singleLine = true,
        textStyle = style,
        cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
        modifier = Modifier.fillMaxWidth().semantics { contentDescription = placeholder },
        decorationBox = { inner ->
            // Inside the field, so tapping anywhere on the pill starts typing.
            Row(
                Modifier.fillMaxWidth()
                    .heightIn(min = 44.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(groupFill)
                    .padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (icon != null)
                    Icon(icon, null, Modifier.size(17.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (value.isEmpty())
                        Text(placeholder, style = style, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    inner()
                }
            }
        },
    )
}

/** Tells the reader something they can only acknowledge. */
@Composable
fun ZuseNotice(title: String, message: String, onDismiss: () -> Unit) =
    ZuseConfirm(title, message, "OK", onConfirm = onDismiss, onDismiss = onDismiss, destructive = false, dismissLabel = null)

/**
 * A small centred confirmation: a title, a line saying what happens, and two side-by-side buttons.
 * [destructive] fills the confirm button red; otherwise it takes the brand fill.
 */
@Composable
fun ZuseConfirm(
    title: String,
    message: String?,
    confirm: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    destructive: Boolean = true,
    busy: Boolean = false,
    confirmEnabled: Boolean = true,
    /** Null leaves only the confirm button. */
    dismissLabel: String? = "Cancel",
    content: (@Composable ColumnScope.() -> Unit)? = null,
) {
    Dialog(onDismissRequest = { if (!busy) onDismiss() }) {
        Surface(
            shape = RoundedCornerShape(26.dp),
            color = if (isZuseDarkTheme()) Color(0xFF232323) else Color.White,
            contentColor = MaterialTheme.colorScheme.onSurface,
            shadowElevation = 16.dp,
            modifier = Modifier.widthIn(max = 320.dp).semantics { paneTitle = title },
        ) {
            Column(Modifier.padding(start = 18.dp, end = 18.dp, top = 18.dp, bottom = 14.dp)) {
                Text(
                    title,
                    style = MaterialTheme.typography.titleMedium,
                    modifier = Modifier.semantics { heading() },
                )
                if (message != null)
                    Text(
                        message,
                        Modifier.padding(top = 4.dp),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                if (content != null) Column(Modifier.padding(top = 12.dp), content = content)
                JoinedButtons(Modifier.fillMaxWidth().padding(top = 16.dp)) {
                    if (dismissLabel != null)
                        JoinedButton(dismissLabel, Joined.Start, onDismiss, Modifier.weight(1f), enabled = !busy)
                    JoinedButton(
                        confirm,
                        if (dismissLabel != null) Joined.End else Joined.Alone,
                        onConfirm,
                        Modifier.weight(1f),
                        tone = if (destructive) ButtonTone.Destructive else ButtonTone.Primary,
                        enabled = confirmEnabled,
                        busy = busy,
                    )
                }
            }
        }
    }
}
