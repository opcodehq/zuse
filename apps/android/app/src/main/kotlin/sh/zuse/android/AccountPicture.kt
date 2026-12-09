package sh.zuse.android

import android.content.Context
import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Person
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.File
import java.security.MessageDigest
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.Request
import sh.zuse.core.RpcClient

/**
 * The account picture, downloaded once and kept in the cache directory so avatars show straight
 * away and offline. Pictures older than a week are fetched again in the background.
 */
object AccountPictures {
    private const val MAXIMUM_AGE = 7L * 24 * 60 * 60 * 1000
    val images = mutableStateMapOf<String, ImageBitmap>()
    private val loading = mutableSetOf<String>()
    /** Pictures that couldn't be fetched this launch, so they keep their fallback. */
    private val failed = mutableSetOf<String>()
    /** Bumped by [clear], so a load that started before sign-out doesn't write its result. */
    private var generation = 0
    private val http by lazy {
        RpcClient.defaultHttp()
            .newBuilder()
            .callTimeout(20, java.util.concurrent.TimeUnit.SECONDS)
            .build()
    }

    private fun directory(context: Context) = File(context.cacheDir, "AccountPictures")

    private fun file(context: Context, url: String) =
        File(
            directory(context),
            MessageDigest.getInstance("SHA-256").digest(url.toByteArray()).joinToString("") {
                "%02x".format(it)
            },
        )

    /** Call on the main thread. */
    suspend fun load(context: Context, url: String) {
        if (url in loading || url in failed) return
        val file = file(context, url)
        loading.add(url)
        try {
            val started = generation
            val cached =
                if (images[url] == null)
                    withContext(Dispatchers.IO) {
                        runCatching { BitmapFactory.decodeFile(file.path)?.asImageBitmap() }
                            .getOrNull()
                    }
                else null
            if (cached != null && started == generation) images[url] = cached
            val stale = System.currentTimeMillis() - file.lastModified() > MAXIMUM_AGE
            if (images[url] != null && !stale) return
            val fetched =
                withContext(Dispatchers.IO) {
                    runCatching {
                            http.newCall(Request.Builder().url(url).build()).execute().use {
                                response ->
                                if (!response.isSuccessful) return@use null
                                val bytes = response.body?.bytes() ?: return@use null
                                val image =
                                    BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
                                        ?: return@use null
                                bytes to image.asImageBitmap()
                            }
                        }
                        .getOrNull()
                }
            if (started != generation) return
            if (fetched == null) {
                failed.add(url)
                return
            }
            images[url] = fetched.second
            withContext(Dispatchers.IO) {
                runCatching {
                    file.parentFile?.mkdirs()
                    val partial = File(file.path + ".partial")
                    partial.writeBytes(fetched.first)
                    partial.renameTo(file)
                }
            }
        } finally {
            loading.remove(url)
        }
    }

    /** Signing out forgets the picture along with the account. */
    fun clear(context: Context) {
        generation++
        images.clear()
        failed.clear()
        directory(context).deleteRecursively()
    }
}

/**
 * The account picture in a circle, falling back to initials on the brand colour, or a person when
 * signed out.
 */
@Composable
internal fun AccountAvatar(workspace: WorkspaceViewModel, size: Dp) {
    val account = workspace.account
    val context = LocalContext.current
    val url = if (workspace.signedIn) account.pictureUrl else null
    LaunchedEffect(url) { if (url != null) AccountPictures.load(context.applicationContext, url) }
    val picture = url?.let { AccountPictures.images[it] }
    val initials =
        (account.displayName ?: account.email)
            ?.split(' ', '.', '@')
            ?.filter { it.isNotBlank() }
            ?.take(2)
            ?.joinToString("") { it.first().uppercase() }
            ?.ifEmpty { null }
    if (picture != null) {
        Image(
            picture,
            null,
            Modifier.size(size)
                .clip(CircleShape)
                .border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .08f), CircleShape),
            contentScale = ContentScale.Crop,
        )
        return
    }
    Box(
        Modifier.size(size)
            .background(
                if (workspace.signedIn && initials != null) brandFill
                else MaterialTheme.colorScheme.onSurface.copy(alpha = .09f),
                CircleShape,
            ),
        contentAlignment = Alignment.Center,
    ) {
        if (workspace.signedIn && initials != null)
            Text(
                initials,
                fontSize = (size.value * .38f).sp,
                fontWeight = FontWeight.SemiBold,
                color = Color(0xFF17220B),
            )
        else
            Icon(
                Icons.Outlined.Person,
                null,
                Modifier.size(size * .5f),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
    }
}
