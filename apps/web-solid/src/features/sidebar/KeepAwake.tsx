// The footer's cup while Zuse keeps this computer awake, and its card: the chats it is for and the setting
// (crates/ui/src/shell/keep_awake.rs).
import { sessionFor, state } from "@/core/store";
import { message } from "@/features/settings/data";
import { t } from "@/features/settings/i18n";
import { chooseKeepAwake, keepAwake, keepAwakeNow, type KeepAwakeWhen, keptAwakeFor } from "@/features/settings/keepAwake";
import { HotCoffee } from "@/ui/HotCoffee";
import { Icon } from "@/ui/Icon";
import { InfoTip, toast, Toggle } from "@/ui/primitives";
import { Popover } from "@kobalte/core/popover";
import { createSignal, For, Show } from "solid-js";
import { selectChat } from "./actions";
import { avatarSpace, projectRemotes, spaceName } from "./model";
import { titleOf } from "./overlay";
import { ProjectAvatar } from "./Row";
import { now, singleLine, time, timeAgo } from "./util";

function Cup() {
  // An open card stays when the work ends under the pointer, and says so.
  const [open, setOpen] = createSignal(false);
  const awake = () => !!keptAwakeFor();
  const title = () =>
    awake() ? t("native-keep_awake_this_computer", "Keeping this computer awake") : t("native-keep_awake_can_sleep", "This computer can sleep now");
  const startedAt = (id: string) => time(sessionFor(id)?.startedAt);
  /** Longest at work first, so a stuck one stands out. */
  const chats = () => (keepAwake()?.chats ?? []).flatMap((id) => state.chats[id] ?? []).sort((a, b) => (startedAt(a.id) || Infinity) - (startedAt(b.id) || Infinity) || 0);
  const when = () => keepAwake()!.when;
  const choose = (when: KeepAwakeWhen) => { chooseKeepAwake(when).catch((cause) => toast(message(cause), "danger")); };
  return (
    <Show when={awake() || open()}>
      <Popover open={open()} onOpenChange={setOpen} placement="top-end" gutter={6}>
        <Popover.Trigger class="sb-fbtn" aria-label={title()} title={title()}>
          <Show when={awake()} fallback={<Icon name="coffee" size={14} />}><HotCoffee size={14} /></Show>
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Content class="menu sb-awake" aria-label={title()}>
            <div class="sb-awake-title">
              <Show when={awake()} fallback={<Icon name="coffee" size={16} />}><HotCoffee size={16} /></Show>
              <span role="status">{title()}</span>
            </div>
            <Show when={chats().length} fallback={<Show when={keepAwakeNow()}>{(why) => <p class="sb-awake-why">{why()}</p>}</Show>}>
              <div class="sb-awake-chats">
                <For each={chats()}>
                  {(chat) => (
                    <button type="button" class="sb-awake-chat" onClick={() => { setOpen(false); selectChat(chat.id); }}>
                      <Show when={avatarSpace(chat)} fallback={<Icon name="folder" size={16} />}>
                        {(space) => <ProjectAvatar name={spaceName(space())} remotes={projectRemotes(space())} />}
                      </Show>
                      <span class="sb-awake-name">{singleLine(titleOf(chat)) || "New session"}</span>
                      <Show when={startedAt(chat.id)}>{(at) => <time>{timeAgo(at(), now())}</time>}</Show>
                    </button>
                  )}
                </For>
              </div>
            </Show>
            <div class="sb-awake-setting">
              <label for="keep-awake-when">
                <span>{t("native-keep_awake_when", "Keep awake")}</span>
                <InfoTip
                  label={t("native-keep_awake_when", "Keep awake")}
                  text={t("native-keep_awake_when_detail", "Won't sleep while a chat works. Closing the lid still puts it to sleep.")}
                  placement="top"
                />
                <Toggle id="keep-awake-when" label={t("native-keep_awake_when", "Keep awake")} checked={when() !== "never"} onChange={(on) => choose(on ? "pluggedIn" : "never")} />
              </label>
              <label for="keep-awake-on-battery" data-disabled={when() === "never" ? "true" : undefined}>
                <span>{t("native-keep_awake_also_on_battery", "Also on battery")}</span>
                <InfoTip
                  label={t("native-keep_awake_also_on_battery", "Also on battery")}
                  text={t("native-keep_awake_also_on_battery_detail", "Stays awake unplugged too. Uses more battery.")}
                  placement="bottom"
                />
                <Toggle
                  id="keep-awake-on-battery"
                  label={t("native-keep_awake_also_on_battery", "Also on battery")}
                  checked={when() === "always"}
                  disabled={when() === "never"}
                  onChange={(on) => choose(on ? "always" : "pluggedIn")}
                />
              </label>
            </div>
          </Popover.Content>
        </Popover.Portal>
      </Popover>
    </Show>
  );
}

export function KeepAwakeMark() {
  return <Show when={keepAwake()}><Cup /></Show>;
}
