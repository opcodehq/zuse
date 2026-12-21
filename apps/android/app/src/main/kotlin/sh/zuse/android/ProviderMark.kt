package sh.zuse.android

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AutoAwesome
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/** The logo for an agent (or model maker when running through Zuse), drawn in one colour. */
@DrawableRes
fun providerLogo(providerId: String, model: String? = null): Int? {
    val id = providerId.lowercase()
    if (id == "zuse") {
        val text = model?.lowercase().orEmpty()
        if (text.isEmpty()) return null
        if ("claude" in text || "anthropic" in text || "opus" in text || "sonnet" in text || "haiku" in text) {
            return R.drawable.provider_claude
        }
        if ("grok" in text || "x-ai" in text || "xai/" in text) return R.drawable.provider_grok
        if ("gemini" in text || "gemma" in text) return R.drawable.provider_gemini
        if ("gpt" in text || "codex" in text || "openai" in text) return R.drawable.provider_codex
        return null
    }
    if (id == "preview" || "openai" in id || "codex" in id) return R.drawable.provider_codex
    if ("anthropic" in id || "claude" in id || id == "cliproxyapi") return R.drawable.provider_claude
    if ("google" in id || "gemini" in id) return R.drawable.provider_gemini
    // Added by hand, an agent has its name after "acp-".
    return when (id.removePrefix("acp-")) {
        "antigravity" -> R.drawable.provider_antigravity
        "cursor" -> R.drawable.provider_cursor
        "devin" -> R.drawable.provider_devin
        "grok" -> R.drawable.provider_grok
        "hermes" -> R.drawable.provider_hermes
        "kiro" -> R.drawable.provider_kiro
        "muse" -> R.drawable.provider_muse
        "omp" -> R.drawable.provider_omp
        "opencode" -> R.drawable.provider_opencode
        "pi" -> R.drawable.provider_pi
        else -> null
    }
}

/** An agent's logo; agents without one get a terminal (added by hand) or sparkles. */
@Composable
fun ProviderMark(
    providerId: String,
    size: Dp = 16.dp,
    modifier: Modifier = Modifier,
    tint: Color = LocalContentColor.current,
    model: String? = null,
) {
    val logo = providerLogo(providerId, model)
    if (logo != null) Icon(painterResource(logo), null, modifier.size(size), tint = tint)
    else
        Icon(
            if (providerId.startsWith("acp-")) Icons.Outlined.Terminal else Icons.Outlined.AutoAwesome,
            null,
            modifier.size(size),
            tint = tint,
        )
}
