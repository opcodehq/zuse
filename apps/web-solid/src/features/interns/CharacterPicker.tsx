// The parts of an Intern's settings shared by the form for a computer and the one for Cloud.
import type { InternConfig } from "@/core/intern-types";
import { Button, Toggle } from "@/ui/primitives";
import { For, Show } from "solid-js";
import { Avatar, defaultAvatar } from "./Avatar";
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
  return (
    <fieldset>
      <legend>Picture</legend>
      <div class="zp-avatar-upload">
        <Avatar avatar={avatar()} image={props.config.avatarImage} size={48} />
        <label class="zp-upload-button">Upload picture<input type="file" aria-label="Upload Intern picture" accept="image/png,image/jpeg" onChange={event => { void upload(event.currentTarget.files?.[0]); event.currentTarget.value = ""; }} /></label>
        <Show when={props.config.avatarImage}><Button size="sm" onClick={() => props.onChange({ avatarImage: undefined })}>Use character</Button></Show>
      </div>
      <p class="zp-muted">PNG or JPEG. Cropped to a 128px square.</p>
      <h3>Character</h3>
      <div class="zp-avatar-options">
        <For each={mascots}>
          {mascot => (
            <button type="button" aria-label={mascot.name} aria-pressed={avatar().mascot === mascot.id ? "true" : "false"} onClick={() => props.onChange({ avatar: { ...avatar(), mascot: mascot.id } })}>
              <Avatar avatar={{ ...avatar(), mascot: mascot.id }} size={32} />
            </button>
          )}
        </For>
      </div>
      <div class="zp-color-options">
        <For each={colors}>
          {color => (
            <button type="button" aria-label={`${color.id} character`} aria-pressed={avatar().color === color.id ? "true" : "false"} style={{ "background-color": cssColor(color.body) }} onClick={() => props.onChange({ avatar: { ...avatar(), color: color.id } })} />
          )}
        </For>
      </div>
    </fieldset>
  );
}

/** Memory is on unless turned off; the weekly review is off unless turned on. */
export function MemoryOptions(props: { config: InternConfig; onChange: (patch: Patch) => void }) {
  return (
    <div class="zp-options">
      <OptionRow title="Automatic memory" note="Saves lasting facts from your messages. Uses model credits.">
        <Toggle label="Automatic memory" checked={props.config.autoMemory !== false} onChange={on => props.onChange({ autoMemory: on ? undefined : false })} />
      </OptionRow>
      <OptionRow title="Weekly memory review" note="Review notes and learn reusable skills. Uses model credits.">
        <Toggle label="Weekly memory review" checked={!!props.config.weeklyReview} onChange={on => props.onChange({ weeklyReview: on || undefined })} />
      </OptionRow>
    </div>
  );
}
export function OptionRow(props: { title: string; note: string; children: import("@solidjs/web").JSX.Element }) {
  return <div class="zp-option"><span><strong>{props.title}</strong><small>{props.note}</small></span>{props.children}</div>;
}
