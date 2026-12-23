// The messages of one cloud workspace that the server has not answered for, and what it says of the rest. A message is
// a row saved first, then the same bytes sent until a receipt or a refusal; nothing else ends a send.
import { actOf, readReceipt, readRecords, readRefusal, refusalWords, type Content, type Intent, type MessageRecord, type Receipt, type Refusal, type RunSelection, type SettingsPick, type SettingsView, type Verb } from "./contract";

/** Rows are kept under this, by account and workspace, so closing the tab loses nothing. Signing out clears them. */
export const OUTBOX = "zuse.web.outbox.v2:";
export function clearOutboxes(storage: Pick<Storage, "length" | "key" | "removeItem"> = localStorage) {
  for (const key of Array.from({ length: storage.length }, (_, index) => storage.key(index))) if (key?.startsWith(OUTBOX)) storage.removeItem(key);
}
const ATTEMPT_MS = 20_000;
export const backoff = (retry: number) => Math.min(500 * 2 ** Math.min(retry - 1, 4), 5_000);

/** A message only this browser has. `draft` is the composer's own; it goes back there unread. */
export interface Row {
  messageId: string; conversation: string; createdAt: number; content: Content; settings: RunSelection | null; intent: Intent;
  draft: unknown; pick: SettingsPick | null;
  /** Files still on this device. They are uploaded before the request is fixed. */
  files: string[];
  /** The request, fixed once: every attempt sends exactly this. */
  bytes?: string;
  /** Answered with a refusal (its words) or a cancelled receipt (""): only handing the draft back is left. */
  back?: string;
}
export interface Port {
  /** The cloud, not the computer: a sleeping or starting computer is online. */
  online(): boolean;
  whenOnline(): Promise<void>;
  /** Each answers with the reply's body, whatever its status. Rejecting is no answer. */
  submit(conversation: string, bytes: string): Promise<unknown>;
  act(conversation: string, messageId: string, bytes: string): Promise<unknown>;
  read(conversation: string, since: number | null): Promise<unknown>;
  /** Uploads the row's files and answers with what the message names them as. Rejects with a refusal when a file is gone. */
  upload(row: Row): Promise<Content["attachments"]>;
  wait(ms: number): Promise<void>;
  load(): Row[];
  save(rows: Row[]): void;
  /** The draft is the person's again. Called until it returns; it may be called twice for one message. */
  back(row: Row, why: string): void;
  changed(conversation: string): void;
}
export interface View { records: MessageRecord[]; sending: Row[]; settings: SettingsView | null; pick: SettingsPick | null }
interface Chat { records: Map<string, MessageRecord>; revision: number | null; settings: SettingsView | null; pick: SettingsPick | null; reading: Promise<void> | null; again: boolean }

export class Outbox {
  private chats = new Map<string, Chat>();
  private lanes = new Set<string>();

  constructor(private readonly port: Port) {
    for (const row of port.load()) if (row.back !== undefined) this.handBack(row); else void this.lane(row.conversation);
  }
  private chat(conversation: string): Chat {
    let chat = this.chats.get(conversation);
    if (!chat) this.chats.set(conversation, chat = { records: new Map(), revision: null, settings: null, pick: null, reading: null, again: false });
    return chat;
  }
  view(conversation: string): View {
    const chat = this.chat(conversation);
    return { records: [...chat.records.values()], sending: this.rows(conversation), settings: chat.settings, pick: chat.pick };
  }
  /** Whether this browser still holds the message. */
  sending(messageId: string) { return this.port.load().some(row => row.messageId === messageId); }
  private rows(conversation: string) { return this.port.load().filter(row => row.conversation === conversation && row.back === undefined); }
  /** Storage is read each time: another tab of this workspace writes it too. */
  private edit(messageId: string, change: Partial<Row> | null): Row | null {
    let found: Row | null = null;
    this.port.save(this.port.load().flatMap(row => (row.messageId !== messageId ? [row] : change ? [found = { ...row, ...change }] : [])));
    return found;
  }

  /** Saves the message and returns; sending goes on by itself, also after a reload. The pick it was written with goes with it. */
  send(message: Pick<Row, "messageId" | "conversation" | "createdAt" | "content" | "settings" | "intent" | "draft" | "files">) {
    const chat = this.chat(message.conversation);
    if (!this.port.load().some(row => row.messageId === message.messageId)) this.port.save([...this.port.load(), { ...message, pick: chat.pick }]);
    chat.pick = null;
    this.port.changed(message.conversation);
    void this.lane(message.conversation);
  }
  /** One at a time, so a conversation's messages are answered in the order they were written. */
  private async lane(conversation: string) {
    if (this.lanes.has(conversation)) return;
    this.lanes.add(conversation);
    try { for (let next; (next = this.rows(conversation)[0]); ) await this.deliver(next); } finally { this.lanes.delete(conversation); }
  }
  private async deliver(row: Row) {
    const here = () => this.rows(row.conversation).some(item => item.messageId === row.messageId);
    if (!row.bytes) {
      const files = row.files.length ? await this.upload(row, here) : [];
      if (!files) return;
      if ("reason" in files) return this.answered(row, files);
      const { messageId, content, settings, intent } = row;
      row = this.edit(messageId, { bytes: JSON.stringify({ messageId, content: { ...content, attachments: files }, settings, intent }) }) ?? row;
    }
    const answer = await this.insist(() => this.port.submit(row.conversation, row.bytes!), here, readReceipt);
    if (answer) this.answered(row, answer);
  }
  /** A file takes as long as it takes; a failed upload starts again where it stopped. */
  private async upload(row: Row, wanted: () => boolean): Promise<Content["attachments"] | Refusal | null> {
    for (let retry = 1; wanted(); retry++) {
      if (!this.port.online()) await this.port.whenOnline();
      try { return await this.port.upload(row); } catch (error) {
        const refusal = readRefusal(error);
        if (refusal) return refusal;
        await this.port.wait(backoff(retry));
      }
    }
    return null;
  }
  /** The same call until it is answered: 20 s an attempt, then a pause that grows to 5 s, for as long as there is a connection. */
  private async insist<T>(call: () => Promise<unknown>, wanted: () => boolean, read: (body: unknown) => T | null, attempts = Infinity): Promise<T | Refusal | null> {
    for (let retry = 1; wanted(); retry++) {
      if (!this.port.online()) await this.port.whenOnline();
      const body = await Promise.race([call(), this.port.wait(ATTEMPT_MS)]).catch((error: unknown) => error);
      const answer = read(body) ?? readRefusal(body);
      if (answer || retry >= attempts) return answer;
      await this.port.wait(backoff(retry));
    }
    return null;
  }
  /** The only place a sent message stops being this browser's: the server has it, or the draft goes back. */
  private answered(row: Row, answer: Receipt | Refusal) {
    const chat = this.chat(row.conversation);
    if ("reason" in answer || answer.state === "cancelled") {
      const back = this.edit(row.messageId, { back: "reason" in answer ? refusalWords(answer) : "" });
      if (back) { chat.pick ??= row.pick; this.handBack(back); }
      return;
    }
    this.edit(row.messageId, null);
    // Until a read brings the record, the receipt and the row say all of it.
    if (answer.revision > (chat.records.get(row.messageId)?.revision ?? -1)) chat.records.set(row.messageId, { ...answer, sessionId: row.conversation, waitingForPerson: false, noticeOpen: false, canRetry: false, acceptedAt: row.createdAt, input: { ...row.content, ...(row.settings ? { runSelection: row.settings } : {}) } });
    // An accepted message's settings are the conversation's from then on.
    if (row.settings && chat.settings) chat.settings = { ...chat.settings, settings: row.settings };
    this.port.changed(row.conversation);
    void this.read(row.conversation);
  }
  private handBack(row: Row) {
    this.port.back(row, row.back ?? "");
    this.edit(row.messageId, null);
    this.port.changed(row.conversation);
  }

  /** Reads what changed since the last read. A call during a read is answered by one that starts after it. */
  read(conversation: string): Promise<void> {
    const chat = this.chat(conversation);
    if (chat.reading) { chat.again = true; return chat.reading; }
    return chat.reading = (async () => {
      try {
        do {
          chat.again = false;
          const page = readRecords(await this.port.read(conversation, chat.revision));
          if (!page) return;
          for (const record of page.records) if (record.revision >= (chat.records.get(record.messageId)?.revision ?? -1)) chat.records.set(record.messageId, record);
          if (page.settings && page.settings.revision >= (chat.settings?.revision ?? 0)) chat.settings = page.settings;
          chat.revision = page.revision;
          chat.again ||= page.more;
          // The answer was lost, the message was not.
          for (const row of this.rows(conversation)) { const record = chat.records.get(row.messageId); if (record) this.answered(row, record); }
          this.port.changed(conversation);
        } while (chat.again);
      } catch { /* The next read asks again from the same revision. */ } finally { chat.reading = null; }
    })();
  }

  /** Cancel, retry, dismiss, edit, move, send now or join the running turn. Rejects with the words to show. */
  async act(conversation: string, messageId: string, verb: Verb, revision = this.chat(conversation).records.get(messageId)?.revision) {
    const bytes = JSON.stringify(actOf(verb, revision));
    const answer = await this.insist(() => this.port.act(conversation, messageId, bytes), () => true, readReceipt, 3);
    // A cancelled message that was still being sent goes back to the composer by this read, or by its own answer.
    void this.read(conversation);
    if (!answer) throw new Error("Couldn't reach the cloud. Try again.");
    if ("reason" in answer) throw new Error(refusalWords(answer));
  }
  /** Changes what the next message runs with. Nobody else sees it until that message is sent. */
  pick(conversation: string, pick: SettingsPick) {
    const chat = this.chat(conversation);
    chat.pick = { ...chat.pick, ...pick };
    this.port.changed(conversation);
  }
}
