package sh.zuse.android

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Mic
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import sh.zuse.core.DictatedText

/**
 * Writes down what you say at the end of a message. The phone listens itself where it can: the
 * on-device recognizer when there is one, otherwise the system recognizer asked to stay offline.
 * Android's recognizer stops after a pause, so it is started again until you stop.
 */
class Dictation(private val context: Context) {
    enum class Phase {
        Off,
        Starting,
        Listening,
        Finishing,
    }

    var phase by mutableStateOf(Phase.Off)
        private set

    /** How loud the last sound was, from 0 to 1, for the button to move with your voice. */
    var level by mutableStateOf(0f)
        private set

    /** Why dictation stopped, when it didn't stop because you asked. */
    var problem by mutableStateOf<String?>(null)

    val active: Boolean
        get() = phase != Phase.Off

    private var recognizer: SpeechRecognizer? = null
    private var read: () -> String = { "" }
    private var write: (String) -> Unit = {}
    /** What was already written, what dictation has made of it, and what was said. */
    private var before = ""
    private var written = ""
    private var said = DictatedText()

    val available: Boolean
        get() =
            SpeechRecognizer.isRecognitionAvailable(context) ||
                (Build.VERSION.SDK_INT >= 31 && SpeechRecognizer.isOnDeviceRecognitionAvailable(context))

    /** Starts listening; what is said goes after [current] through [update]. Needs the microphone. */
    fun start(current: () -> String, update: (String) -> Unit) {
        if (phase != Phase.Off) return
        problem = null
        read = current
        write = update
        before = current()
        written = before
        said = DictatedText()
        phase = Phase.Starting
        try {
            listen()
        } catch (failure: Exception) {
            end()
            problem = "Dictation isn’t working right now. Try again in a moment."
        }
    }

    /** Stops listening; the last words heard are still written. */
    fun finish() {
        if (phase != Phase.Listening) return end()
        phase = Phase.Finishing
        recognizer?.stopListening()
    }

    /** Stops at once, with what is written so far. */
    fun end() {
        if (phase == Phase.Off) return
        phase = Phase.Off
        level = 0f
        recognizer?.destroy()
        recognizer = null
    }

    private fun listen() {
        val onDevice = Build.VERSION.SDK_INT >= 31 && SpeechRecognizer.isOnDeviceRecognitionAvailable(context)
        val next =
            recognizer
                ?: (if (onDevice) SpeechRecognizer.createOnDeviceSpeechRecognizer(context)
                    else SpeechRecognizer.createSpeechRecognizer(context))
                    .also {
                        it.setRecognitionListener(listener)
                        recognizer = it
                    }
        next.startListening(
            Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
                .putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, context.packageName)
        )
    }

    /** Writes what was heard; false when the text was changed meanwhile, which ends dictation. */
    private fun hear(results: Bundle?, settled: Boolean, closing: Boolean = false): Boolean {
        val heard = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull() ?: return true
        if (read() != written) {
            end()
            return false
        }
        said.hear(heard, settled, closing)
        written = said.appended(before)
        write(written)
        return true
    }

    private val listener =
        object : RecognitionListener {
            override fun onReadyForSpeech(params: Bundle?) {
                if (phase == Phase.Starting) phase = Phase.Listening
            }

            override fun onBeginningOfSpeech() {}

            override fun onRmsChanged(rmsdB: Float) {
                level = ((rmsdB + 2f) / 12f).coerceIn(0f, 1f)
            }

            override fun onBufferReceived(buffer: ByteArray?) {}

            override fun onEndOfSpeech() {}

            override fun onPartialResults(partialResults: Bundle?) {
                if (phase == Phase.Listening || phase == Phase.Finishing) hear(partialResults, settled = false)
            }

            override fun onResults(results: Bundle?) {
                val finishing = phase == Phase.Finishing
                if (!hear(results, settled = true, closing = finishing)) return
                // The recognizer stopped at a pause; keep listening until asked to stop.
                if (phase == Phase.Listening) listen() else end()
            }

            override fun onError(error: Int) {
                when {
                    phase == Phase.Off -> Unit
                    phase == Phase.Finishing -> end()
                    // Silence: listen on, as the person hasn't stopped dictating.
                    error == SpeechRecognizer.ERROR_NO_MATCH || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT ->
                        if (phase == Phase.Listening) listen() else end()
                    else -> {
                        end()
                        problem =
                            when (error) {
                                SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS ->
                                    "Let Zuse use the microphone in Settings to dictate."
                                SpeechRecognizer.ERROR_NETWORK,
                                SpeechRecognizer.ERROR_NETWORK_TIMEOUT ->
                                    "Dictation needs a speech model on this phone. Download one in your keyboard's voice settings."
                                else -> "Dictation isn’t working right now. Try again in a moment."
                            }
                    }
                }
            }

            override fun onEvent(eventType: Int, params: Bundle?) {}
        }
}

/** A composer's dictation, ended when the composer leaves the screen. */
@Composable
fun rememberDictation(): Dictation {
    val context = LocalContext.current
    val dictation = remember { Dictation(context.applicationContext) }
    DisposableEffect(dictation) { onDispose { dictation.end() } }
    return dictation
}

/**
 * The composer's microphone: tap to dictate into [text], tap again to stop. It asks for the
 * microphone the first time, and moves with your voice while listening.
 */
@Composable
fun DictationButton(
    dictation: Dictation,
    text: () -> String,
    onText: (String) -> Unit,
    enabled: Boolean = true,
) {
    val context = LocalContext.current
    val permission =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (granted) dictation.start(text, onText)
            else dictation.problem = "Let Zuse use the microphone in Settings to dictate."
        }
    if (!dictation.available) return
    val listening = dictation.active
    val pulse by animateFloatAsState(if (listening) 1f + dictation.level * .25f else 1f, label = "dictation level")
    IconButton(
        {
            if (listening) dictation.finish()
            else if (
                ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                    PackageManager.PERMISSION_GRANTED
            )
                dictation.start(text, onText)
            else permission.launch(Manifest.permission.RECORD_AUDIO)
        },
        enabled = enabled || listening,
        modifier = Modifier.size(44.dp),
    ) {
        Box(
            Modifier.size(32.dp)
                .scale(pulse)
                .clip(CircleShape)
                .background(
                    if (listening) MaterialTheme.colorScheme.primary.copy(alpha = .16f)
                    else androidx.compose.ui.graphics.Color.Transparent
                ),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                if (listening) Icons.Outlined.Check else Icons.Outlined.Mic,
                if (listening) "Stop dictating" else "Dictate",
                Modifier.size(18.dp),
                tint =
                    if (listening) MaterialTheme.colorScheme.primary
                    else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}
