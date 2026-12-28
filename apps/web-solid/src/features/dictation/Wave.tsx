// How much of the speech model has arrived, as speech that fills in (crates/ui/src/dictation/waveform.rs).
import { For } from "solid-js";

const BARS = 48;
const HEIGHT = 32;

/** Words with short pauses between. */
const bars = Array.from({ length: BARS }, (_, at) => {
  const word = Math.abs(Math.sin(at * 0.31));
  const sound = 0.55 + 0.45 * Math.sin(at * 1.7) * Math.cos(at * 0.83 + 1);
  return Math.max(3, word * sound * HEIGHT);
});

export function Wave(props: { fraction: number }) {
  return (
    <svg class="dct-wave" viewBox={`0 0 ${BARS * 6 - 3} ${HEIGHT}`} aria-hidden="true">
      <For each={bars}>
        {(height, at) => <rect x={at() * 6} y={(HEIGHT - height) / 2} width="3" height={height} rx="1.5" data-filled={at() < props.fraction * BARS ? "" : undefined} />}
      </For>
    </svg>
  );
}
