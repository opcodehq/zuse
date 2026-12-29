// The person's own words: names and terms the connected computer writes their way (crates/ui/src/dictation/words.rs).
import { t } from "@/features/settings/i18n";
import { ActionButton, Card, Group } from "@/features/settings/widgets";
import { Icon } from "@/ui/Icon";
import { createSignal, For, Show } from "solid-js";
import { changeWords, words, type WordChange } from "./sources";

export function Words() {
  const [write, setWrite] = createSignal("");
  const [heard, setHeard] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const [changing, setChanging] = createSignal(false);
  let first!: HTMLInputElement;

  const change = async (next: WordChange) => {
    if (changing()) return;
    setChanging(true);
    const problem = await changeWords(next);
    setChanging(false);
    setError(problem);
    if (problem || !("save" in next)) return;
    // What was typed meanwhile is the next word.
    if (write() === next.save.write) setWrite("");
    if (heard() === next.save.heard?.[0]) setHeard("");
    first.focus();
  };
  const add = (event: SubmitEvent) => {
    event.preventDefault();
    if (write().trim()) void change({ save: { write: write(), heard: [heard()] } });
    else first.focus();
  };
  const writeLabel = () => t("native-dictation_word_write", "Add a word, such as Tokio");
  const heardLabel = () => t("native-dictation_word_heard", "Heard as (optional)");

  return (
    <Show when={words()}>
      {list => (
        <Group title={t("native-dictation_words", "Your words")} description={t("native-dictation_words_about", "Names and terms dictation should get right. Words that sound the same are corrected too.")}>
          <Card>
            <form class="st-row dct-word-form" onSubmit={add}>
              <input ref={first} class="st-field" value={write()} placeholder={writeLabel()} aria-label={writeLabel()} autocomplete="off" spellcheck="false" onInput={event => setWrite(event.currentTarget.value)} />
              <input class="st-field" value={heard()} placeholder={heardLabel()} aria-label={heardLabel()} autocomplete="off" spellcheck="false" onInput={event => setHeard(event.currentTarget.value)} />
              <ActionButton type="submit">{t("common-add", "Add")}</ActionButton>
              <Show when={error()}>{message => <p class="st-desc dct-word-problem" role="alert">{message()}</p>}</Show>
            </form>
            <Show when={list().length > 0}>
              <ul class="st-row dct-word-list">
                <For each={list()}>
                  {word => {
                    const remove = () => t("native-dictation_word_remove", "Remove { $word }", { word: word.write });
                    return (
                      <li class="dct-word">
                        <Show when={word.heard?.length}><span class="dct-word-heard">{word.heard!.join(", ")} →</span></Show>
                        <span class="dct-word-write">{word.write}</span>
                        <button type="button" class="st-icon-action" aria-label={remove()} title={remove()} onClick={() => void change({ remove: word.write })}>
                          <Icon name="close" size={10} />
                        </button>
                      </li>
                    );
                  }}
                </For>
              </ul>
            </Show>
          </Card>
        </Group>
      )}
    </Show>
  );
}
