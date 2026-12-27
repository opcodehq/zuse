// The parts of an Intern's settings shared by the New Intern dialog and the panel's editor.
import type { JSX } from "@solidjs/web";
import { For, Show } from "solid-js";
import type { InternConfig } from "@/core/intern-types";
import { Icon } from "@/ui/Icon";
import { Toggle } from "@/ui/primitives";
import { Avatar, defaultAvatar } from "./Avatar";
import { Stepper } from "./Controls";
import { cssColor } from "./mascot-draw";
import { colors, mascots } from "./mascots";

type Patch = Partial<InternConfig>;

export function CharacterPicker(props: { id: string; config: InternConfig; onChange: (patch: Patch) => void; onError: (error: string | null) => void }) {
  const avatar = () => props.config.avatar ?? defaultAvatar(props.id);
  const upload = async (file: File | undefined) => {
    if (!file) return;
    if (!["image/png", "image/jpeg"].includes(file.type) || file.size > 10 * 1024 * 1024) return props.onError("Choose a PNG or JPEG under 10 MB.");
    let bitmap: ImageBitmap | undefined;
    try {
      bitmap = await createImageBitmap(file);
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 128;
      const context = canvas.getContext("2d");
      if (!context) throw new Error("Image preview is unavailable.");
      const edge = Math.min(bitmap.width, bitmap.height);
      context.drawImage(bitmap, (bitmap.width - edge) / 2, (bitmap.height - edge) / 2, edge, edge, 0, 0, 128, 128);
      const image = canvas.toDataURL("image/png");
      if (image.length > 96 * 1024) throw new Error("This picture is too large. Try a smaller image.");
      props.onChange({ avatarImage: image });
      props.onError(null);
    } catch {
      props.onError("Could not read this picture. Choose a different PNG or JPEG.");
    } finally {
      bitmap?.close();
    }
  };
  // Picking a character always shows it, so it also puts an uploaded image away.
  const pick = (next: Partial<ReturnType<typeof avatar>>) => props.onChange({ avatar: { ...avatar(), ...next }, avatarImage: undefined });
  const other = <T,>(list: readonly T[], current: T | undefined) => { const rest = list.filter(item => item !== current); return rest[Math.floor(Math.random() * rest.length)]!; };
  const shuffle = () => pick({ mascot: other(mascots, mascots.find(m => m.id === avatar().mascot)).id, color: other(colors, colors.find(c => c.id === avatar().color)).id });
  return (
    <div class="zp-character" role="group" aria-label="Character">
      <div class="zp-avatar-options">
        <For each={mascots}>
          {mascot => (
            <button type="button" aria-label={mascot.name} title={mascot.name} aria-pressed={!props.config.avatarImage && avatar().mascot === mascot.id ? "true" : "false"} onClick={() => pick({ mascot: mascot.id })}>
              <Avatar avatar={{ ...avatar(), mascot: mascot.id }} size={30} />
            </button>
          )}
        </For>
      </div>
      <div class="zp-character-row">
        <div class="zp-color-options">
          <For each={colors}>
            {color => <button type="button" aria-label={`${color.id} character`} aria-pressed={avatar().color === color.id ? "true" : "false"} style={{ "background-color": cssColor(color.body) }} onClick={() => pick({ color: color.id })} />}
          </For>
        </div>
        <button type="button" class="zp-quiet" onClick={shuffle}><Icon name="refresh" size={13} />Shuffle</button>
      </div>
      <div class="zp-character-row">
        <label class="zp-quiet zp-upload-button"><Icon name="upload" size={13} />{props.config.avatarImage ? "Replace image" : "Upload image"}
          <input type="file" aria-label="Upload Intern picture" accept="image/png,image/jpeg" onChange={event => { void upload(event.currentTarget.files?.[0]); event.currentTarget.value = ""; }} />
        </label>
        <Show when={props.config.avatarImage}><button type="button" class="zp-quiet" onClick={() => props.onChange({ avatarImage: undefined })}>Use character</button></Show>
      </div>
    </div>
  );
}

export function OptionRow(props: { title: string; note: string; children: JSX.Element }) {
  return <div class="zp-option"><span><strong>{props.title}</strong><small>{props.note}</small></span>{props.children}</div>;
}

/** Memory is on unless turned off; the weekly review is off unless turned on. */
export function MemoryOptions(props: { config: InternConfig; onChange: (patch: Patch) => void }) {
  return (
    <>
      <OptionRow title="Automatic memory" note="Saves lasting facts from your messages. Uses model credits.">
        <Toggle label="Automatic memory" checked={props.config.autoMemory !== false} onChange={on => props.onChange({ autoMemory: on ? undefined : false })} />
      </OptionRow>
      <OptionRow title="Weekly memory review" note="Review notes and learn reusable skills. Uses model credits.">
        <Toggle label="Weekly memory review" checked={!!props.config.weeklyReview} onChange={on => props.onChange({ weeklyReview: on || undefined })} />
      </OptionRow>
    </>
  );
}

export function LimitOptions(props: { config: InternConfig; onChange: (patch: Patch) => void }) {
  return (
    <>
      <OptionRow title="Threads at once" note="How many threads it runs in parallel"><Stepper label="Threads at once" min={1} max={32} value={props.config.maxConcurrentWorkers} onChange={value => props.onChange({ maxConcurrentWorkers: value })} /></OptionRow>
      <OptionRow title="Follow-ups per thread" note="Automatic nudges before a thread waits for you"><Stepper label="Follow-ups per thread" min={0} max={32} value={props.config.maxFollowups} onChange={value => props.onChange({ maxFollowups: value })} /></OptionRow>
    </>
  );
}
