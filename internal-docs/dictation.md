# Dictation

A recording goes in, its words go into the message box, and nothing is kept.

## Who listens

`DictationSource` in `crates/protocol/src/dictation.rs` names the choices. The person's choice is a setting of the client, and the client names it in every request.

| Source | Where | Method |
| --- | --- | --- |
| `system` | macOS 26 and later, `SpeechAnalyzer` | `Dictate` |
| `local` | Cohere Transcribe 2.0 Nano on the computer | `Dictate` |
| `local-multilingual` | Whisper large v3 turbo on the computer | `Dictate` |
| `codex` | OpenAI, with the computer's Codex sign-in | `TranscribeDictation` |

`Dictate` can't reach Codex, and an engine from before it answers "unknown method". So audio meant for the computer never leaves it, whatever mix of versions is talking. Clients say "Update Zuse" in that case and never fall back to Codex.

`WatchDictation` streams the choices with their state (ready, needs a download, downloading, checking, failed). `ChangeDictationModel` downloads, cancels and removes. `WarmDictation` loads the model while the person starts to speak.

`WatchDictation` also carries the person's own words, and `ChangeDictationWords` adds or removes one. An engine that can't keep words leaves the field out, and clients then hide the list. There is one list per computer, in `speech/words.json` of its data folder.

The desktop always asks the engine on its own computer, also when the open chat runs on another one: the microphone is here. The web client asks the computer it is connected to, and says so by name.

## Starting and stopping

On the desktop a release within 300 ms is a tap, and the recording goes on until the next press. A longer hold ends on release, also when the window loses focus, because the release then goes elsewhere. The web client only taps.

A tapped recording goes on while another window has focus. It ends, and keeps its words, when the person moves on inside Zuse, where the microphone's controls may be out of sight, and after 150 seconds. Opening another chat or pressing Escape drops it.

## `crates/speech`

`Speech::shared` gives every open workspace the same service for a data folder. `Speech` is the whole interface: `watch`, `download`, `cancel`, `remove`, `warm`, `transcribe`, `change_words`, `spell`. Behind it:

- **The recognizer is its own process.** The program starts itself again with `--zuse-speech-host`. Audio goes in over stdin, text comes back over stdout, and stderr is dropped because the libraries may print. A crash costs one phrase, cancelling ends the process, and after a minute without use the process ends and takes the model's memory with it. `main` must call `speech_host::requested()` before anything reads the arguments.
- **Models** are pinned in `catalog.rs` by revision, size and SHA-256. A download continues where it stopped, is checked, and only then gets its real name.
- **Vocabulary.** `vocabulary.rs` writes names such as TypeScript and kubectl the way programmers do, and the person's own words their way. An own word also replaces what sounds the same in English (`sound`), never inside a path or an identifier. Whisper and Apple's recognizer get both lists as hints. Codex gets neither: its text is corrected here.
- **macOS.** `native/AppleSpeech.swift` is compiled by `build.rs`. It is offered only when the system can recognize the person's language on the device.

## Building

The speech engine is C++ compiled with CMake by `transcribe-cpp-sys`. `.cargo/config.toml` pins the processor features to AVX2, so a release never depends on the machine that built it; `host::supported_processor` checks for them before any of that code runs. On Apple silicon it uses Metal, everywhere else the processor. macOS compiles the Metal code the first time, which took 18 seconds on a virtual M1, so a finished download loads the model once.

Only `zuse` and `zuse-cli` include it, through the engine's `speech` feature. Cloud programs build without it.

## Changing a model

Add its file to `catalog.rs` with the exact revision, then compare both on real recordings:

```sh
python3 scripts/cargo_dev.py build --release -p zuse-cli
scripts/measure-speech.py "$(python3 scripts/cargo_dev.py --print-target-dir)/release/zuse-cli" model.gguf speech.wav
```

It prints the time to load, the time for each file, the memory at its highest and the text.
