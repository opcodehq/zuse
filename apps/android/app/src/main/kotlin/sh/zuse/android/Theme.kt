package sh.zuse.android

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val light =
    lightColorScheme(
        primary = Color(0xFF486900),
        onPrimary = Color.White,
        primaryContainer = Color(0xFFE6EFD3),
        onPrimaryContainer = Color(0xFF314800),
        secondary = Color(0xFF62665B),
        onSecondary = Color.White,
        tertiary = Color(0xFF486900),
        onTertiary = Color.White,
        tertiaryContainer = Color(0xFFE6EFD3),
        onTertiaryContainer = Color(0xFF314800),
        inversePrimary = Color(0xFF89CA21),
        surfaceTint = Color(0xFF486900),
        outline = Color(0xFF74796B),
        secondaryContainer = Color(0xFFE8EDDF),
        onSecondaryContainer = Color(0xFF20251A),
        background = Color(0xFFF7F7F5),
        onBackground = Color(0xFF171716),
        surface = Color(0xFFF7F7F5),
        onSurface = Color(0xFF171716),
        surfaceContainerLowest = Color.White,
        surfaceContainerLow = Color(0xFFF7F7F5),
        surfaceContainer = Color.White,
        surfaceContainerHigh = Color(0xFFF0F0ED),
        surfaceContainerHighest = Color(0xFFECECEA),
        onSurfaceVariant = Color(0xFF686862),
        outlineVariant = Color(0x17171716),
    )
private val dark =
    darkColorScheme(
        primary = Color(0xFF89CA21),
        onPrimary = Color(0xFF17220B),
        primaryContainer = Color(0xFF2D3A1B),
        onPrimaryContainer = Color(0xFFCAE9A0),
        secondary = Color(0xFFC2C9B6),
        onSecondary = Color(0xFF20251A),
        onSecondaryContainer = Color(0xFFE8EDDF),
        tertiary = Color(0xFF89CA21),
        onTertiary = Color(0xFF17220B),
        tertiaryContainer = Color(0xFF2D3A1B),
        onTertiaryContainer = Color(0xFFCAE9A0),
        inversePrimary = Color(0xFF486900),
        surfaceTint = Color(0xFF89CA21),
        outline = Color(0xFF909785),
        secondaryContainer = Color(0xFF3E4634),
        background = Color(0xFF0F0F0F),
        onBackground = Color(0xFFEDEDEB),
        surface = Color(0xFF0F0F0F),
        onSurface = Color(0xFFEDEDEB),
        surfaceContainerLowest = Color(0xFF0B0B0B),
        surfaceContainerLow = Color(0xFF191919),
        surfaceContainer = Color(0xFF1F1F1F),
        surfaceContainerHigh = Color(0xFF282828),
        surfaceContainerHighest = Color(0xFF333333),
        onSurfaceVariant = Color(0xFFAAAAA4),
        outlineVariant = Color(0x17FFFFFF),
    )

internal data class NativeAppearance(
    val value: String = "system",
    val select: (String) -> Unit = {},
    /** "flat" or "solid": how Intern characters are drawn. */
    val mascots: String = "flat",
    val selectMascots: (String) -> Unit = {},
)

internal val LocalNativeAppearance = staticCompositionLocalOf { NativeAppearance() }

@Composable
internal fun isZuseDarkTheme(): Boolean =
    when (LocalNativeAppearance.current.value) {
        "dark" -> true
        "light" -> false
        else -> isSystemInDarkTheme()
    }

val brandFill: Color
    @Composable get() = if (isZuseDarkTheme()) Color(0xFF89CA21) else Color(0xFF81BF1D)

/** Shared measurements and palette mirror apps/ios/App/NativePlatform.swift and ChatsTab.swift. */
val sendFill: Color
    @Composable get() = if (isZuseDarkTheme()) Color(0xFF487408) else Color(0xFF528304)

val userMessageFill: Color
    @Composable get() = if (isZuseDarkTheme()) Color(0xFF262628) else Color(0xFFEAEAE6)

@Composable
fun ZuseTheme(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val preferences =
        remember(context) {
            context.getSharedPreferences("native-appearance", android.content.Context.MODE_PRIVATE)
        }
    var appearance by remember {
        mutableStateOf(preferences.getString("appearance", "system") ?: "system")
    }
    var mascots by remember {
        mutableStateOf(preferences.getString("mascots", "flat") ?: "flat")
    }
    CompositionLocalProvider(
        LocalNativeAppearance provides
            NativeAppearance(
                appearance,
                {
                    appearance = it
                    preferences.edit().putString("appearance", it).apply()
                },
                mascots,
                {
                    mascots = it
                    preferences.edit().putString("mascots", it).apply()
                },
            )
    ) {
        MaterialTheme(
            colorScheme = if (isZuseDarkTheme()) dark else light,
            typography =
                Typography(
                    titleMedium =
                        TextStyle(
                            fontSize = 17.sp,
                            lineHeight = 22.sp,
                            fontWeight = FontWeight.SemiBold,
                        ),
                    bodyLarge = TextStyle(fontSize = 17.sp, lineHeight = 24.sp),
                    bodyMedium = TextStyle(fontSize = 15.sp, lineHeight = 21.sp),
                    bodySmall = TextStyle(fontSize = 13.sp, lineHeight = 18.sp),
                    labelLarge =
                        TextStyle(
                            fontSize = 15.sp,
                            lineHeight = 20.sp,
                            fontWeight = FontWeight.Medium,
                        ),
                    labelMedium = TextStyle(fontSize = 12.5.sp, lineHeight = 17.sp),
                    labelSmall = TextStyle(fontSize = 11.sp, lineHeight = 15.sp),
                ),
            shapes =
                Shapes(
                    small = RoundedCornerShape(12.dp),
                    medium = RoundedCornerShape(12.dp),
                    large = RoundedCornerShape(12.dp),
                    // Bottom sheets round their top corners from this one.
                    extraLarge = RoundedCornerShape(26.dp),
                ),
            content = content,
        )
    }
}
