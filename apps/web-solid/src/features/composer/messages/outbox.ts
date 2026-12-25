// The messages of this account that the server has not answered for, and what it says of the open workspace's. A
// message is a row saved first, then the same bytes sent until a receipt or a refusal; nothing else ends a send. Any
// page of the account sends every row, so a message doesn't wait for its own workspace to be opened again.
import { actOf, readReceipt, readRecords, readRefusal, refusalWords, submitOf, type Content, type Intent, type MessageRecord, type Receipt, type Refusal, type Reply, type RunSelection, type SettingsPick, type SettingsView, type Verb } from "./contract";

/** Rows are kept under this, by account, so closing the tab loses nothing. Signing out clears them. */
export const OUTBOX = "zuse.web.outbox.v2:";
export function clearOutboxes(storage: Pick<Storage, "length" | "key" | "removeItem"> = localStorage) {
  for (const key of Array.from({ length: storage.length }, (_, index) => storage.key(index))) if (key?.startsWith(OUTBOX)) storage.removeItem(key);
}
/** How long an attempt gets, and the pauses between attempts; the last one repeats. */
export const TIMING = { attemptMs: 20_000, backoffMs: [500, 1_000, 2_000, 4_000, 5_000] };

/** A message only this browser has. `draft` is the composer's own; it goes back there unread. */
export interface Row {
  /** `conversation` names the workspace and the chat; only the page decides how. */
  messageId: string; conversation: string; createdAt: number; content: Content; settings: RunSelection | null; intent: Intent;
  draft: unknown; pick: SettingsPick | null;
  /** Files still on this device. They are uploaded before the request is fixed; from then on `content` names them. */
  files: string[];
  /** The request, fixed once: every attempt sends exactly this. */
  bytes?: string;
  /** Answered with a refusal (its words) or a cancelled receipt (""): only handing the draft back is left. */
  back?: string;
  /** The files a refusal says the cloud no longer has, by asset id. */
  missing?: string[];
  /** The person removed it: once it is cancelled nothing goes back to the composer. */
  discard?: boolean;
}
export interface Port {
  /** The cloud, not the computer: a sleeping or starting computer is online. */
  online(): boolean;
  whenOnline(): Promise<void>;
  /** Each answers with what came back, whatever its status. Rejecting is no answer. */
  submit(conversation: string, bytes: string): Promise<Reply>;
  act(conversation: string, messageId: string, bytes: string): Promise<Reply>;
  read(conversation: string, since: number | null): Promise<Reply>;
  /** Uploads the row's files and answers with what the message names them as. Rejects with a refusal's reply when a file is gone. */
  upload(row: Row): Promise<Content["attachments"]>;
  wait(ms: number): Promise<void>;
  load(): Row[];
  save(rows: Row[]): void;
  /** Whether this page is the row's own workspace: only there are its files and its composer. */
  here(row: Row): boolean;
  /** The draft is the person's again. Called until it returns; it may be called twice for one message. */
  back(row: Row, why: string): void;
  changed(conversation: string): void;
}
export interface View { records: MessageRecord[]; sending: Row[]; settings: SettingsView | null; pick: SettingsPick | null; paused: boolean; /** The server refused the read: the words and code to show instead of an empty conversation. */ unavailable: string | null }
interface Chat { records: Map<string, MessageRecord>; revision: number | null; settings: SettingsView | null; pick: SettingsPick | null; paused: boolean; unavailable: string | null; reading: Promise<void> | null; again: boolean }

export class Outbox {
  private chats = new Map<string, Chat>();
  private lanes = new Set<string>();
  /** Ends the wait for an answer to a message that is no longer being sent, so the next one goes at once. */
  private over = new Map<string, () => void>();

  constructor(private readonly port: Port, private readonly timing = TIMING) {
    for (const row of port.load()) if (row.back !== undefined) this.handBack(row); else void this.lane(row.conversation);
  }
  private chat(conversation: string): Chat {
    let chat = this.chats.get(conversation);
    if (!chat) this.chats.set(conversation, chat = { records: new Map(), revision: null, settings: null, pick: null, paused: false, unavailable: null, reading: null, again: false });
    return chat;
  }
  view(conversation: string): View {
    const chat = this.chat(conversation);
    return { records: [...chat.records.values()], sending: this.rows(conversation), settings: chat.settings, pick: chat.pick, paused: chat.paused, unavailable: chat.unavailable };
  }
  /** Whether this browser still holds the message. */
  sending(messageId: string) { return this.port.load().some(row => row.messageId === messageId); }
  private rows(conversation: string) { return this.port.load().filter(row => row.conversation === conversation && row.back === undefined); }
  /** Storage is read each time: another tab of this workspace writes it too. */
  private edit(messageId: string, change: Partial<Row> | null): Row | null {
    let found: Row | null = null;
    this.port.save(this.port.load().flatMap(row => (row.messageId !== messageId ? [row] : change ? [found = { ...row, ...change }] : [])));
    if (!change || change.back !== undefined) this.over.get(messageId)?.();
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
    try {
      // A message whose files are on another page waits for that page, and the ones after it with it.
      for (let next; (next = this.rows(conversation)[0]) && (next.bytes || !next.files.length || this.port.here(next)); ) await this.deliver(next);
    } finally { this.lanes.delete(conversation); }
  }
  private async deliver(row: Row) {
    const over = new Promise<null>(resolve => this.over.set(row.messageId, () => resolve(null)));
    try { await Promise.race([this.attempt(row), over]); } finally { this.over.delete(row.messageId); }
  }
  private async attempt(row: Row) {
    const here = () => this.rows(row.conversation).some(item => item.messageId === row.messageId);
    if (!row.bytes) {
      const files = row.files.length ? await this.upload(row, here) : [];
      if (!files) return;
      if ("reason" in files) return this.answered(row, files);
      const { messageId, settings, intent } = row;
      // Files a draft brought along are the server's already: they are named, not uploaded again.
      const content = { ...row.content, attachments: [...row.content.attachments, ...files] };
      row = this.edit(messageId, { content, files: [], bytes: JSON.stringify(submitOf(messageId, content, settings, intent)) }) ?? row;
    }
    const answer = await this.insist(() => this.port.submit(row.conversation, row.bytes!), here, readReceipt);
    if (answer) this.answered(row, answer);
  }
  private pause(retry: number) { return this.timing.backoffMs[Math.min(retry, this.timing.backoffMs.length) - 1]!; }
  /** A file takes as long as it takes; a failed upload starts again where it stopped. */
  private async upload(row: Row, wanted: () => boolean): Promise<Content["attachments"] | Refusal | null> {
    for (let retry = 1; wanted(); retry++) {
      while (!this.port.online()) await this.port.whenOnline();
      try { return await this.port.upload(row); } catch (error) {
        const refusal = readRefusal(error);
        if (refusal) return refusal;
        await this.port.wait(this.pause(retry));
      }
    }
    return null;
  }
  /** The same call until it is answered: an attempt, a pause that grows, the next attempt, for as long as there is a connection. */
  private async insist<T>(call: () => Promise<unknown>, wanted: () => boolean, read: (body: unknown) => T | null, attempts = Infinity): Promise<T | Refusal | null> {
    for (let retry = 1; wanted(); retry++) {
      while (!this.port.online()) await this.port.whenOnline();
      const body = await Promise.race([call(), this.port.wait(this.timing.attemptMs)]).catch((error: unknown) => error);
      const answer = read(body) ?? readRefusal(body);
      if (answer || retry >= attempts) return answer;
      await this.port.wait(this.pause(retry));
    }
    return null;
  }
  /** The only place a sent message stops being this browser's: the server has it, or the draft goes back. */
  private answered(row: Row, answer: Receipt | Refusal) {
    const chat = this.chat(row.conversation);
    if (!("reason" in answer) && answer.state === "cancelled" && this.rows(row.conversation).find(item => item.messageId === row.messageId)?.discard) {
      this.edit(row.messageId, null);
      return this.port.changed(row.conversation);
    }
    if ("reason" in answer || answer.state === "cancelled") {
      const back = this.edit(row.messageId, "reason" in answer ? { back: refusalWords(answer), ...(answer.missing ? { missing: answer.missing } : {}) } : { back: "" });
      if (back) { chat.pick ??= row.pick; this.handBack(back); }
      return;
    }
    this.edit(row.messageId, null);
    // Until a read brings the record, the receipt and the row say all of it.
    // Its settings are the conversation's from then on, unless the server kept the conversation's own.
    const taken = answer.settingsKept ? null : row.settings;
    if (answer.revision > (chat.records.get(row.messageId)?.revision ?? -1)) chat.records.set(row.messageId, { ...answer, origin: "app", intent: row.intent === "queue" || (row.intent === "join-turn" && row.content.attachments.length) ? "queue" : "run", sessionId: row.conversation, waitingForPerson: false, noticeOpen: false, canRetry: false, acceptedAt: row.createdAt, input: { ...row.content, ...(taken ? { runSelection: taken } : {}) } as MessageRecord["input"] });
    if (taken && chat.settings) chat.settings = { ...chat.settings, settings: taken as SettingsView["settings"] };
    this.port.changed(row.conversation);
    void this.read(row.conversation);
  }
  private handBack(row: Row) {
    if (!this.port.here(row)) return;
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
          const reply = await this.port.read(conversation, chat.revision);
          const page = readRecords(reply);
          if (!page) {
            // A refused read is said: a conversation the server does not know must never look like an empty one.
            const refusal = readRefusal(reply);
            if (refusal) { chat.unavailable = refusalWords(refusal); this.port.changed(conversation); }
            return;
          }
          chat.unavailable = null;
          for (const record of page.records) if (record.revision >= (chat.records.get(record.messageId)?.revision ?? -1)) chat.records.set(record.messageId, record);
          if (page.settings && page.settings.revision >= (chat.settings?.revision ?? 0)) chat.settings = page.settings;
          chat.paused = !!page.paused;
          chat.revision = page.revision;
          chat.again ||= page.more;
          this.port.changed(conversation);
        } while (chat.again);
      } catch { /* The next read asks again from the same revision. */ } finally { chat.reading = null; }
    })();
  }

  /**
   * Cancel, retry, dismiss, edit, move, send now or join the running turn. Rejects with the words to show. A cancelled
   * message is the person's draft again, whether the server ever had it or not, unless they removed it (`discard`):
   * that is saved first, so the answer to the cancel only ever deletes it.
   */
  async act(conversation: string, messageId: string, verb: Verb, revision = this.chat(conversation).records.get(messageId)?.revision, discard = false) {
    const bytes = JSON.stringify(actOf(verb, revision));
    // As it was when the person acted: its own answer, or a read, may change it before this act's answer is here.
    const record = this.chat(conversation).records.get(messageId);
    const was = this.rows(conversation).find(item => item.messageId === messageId);
    if (discard) this.edit(messageId, { discard: true });
    const answer = await this.insist(() => this.port.act(conversation, messageId, bytes), () => true, readReceipt, 3);
    if (answer && !("reason" in answer) && answer.state === "cancelled" && verb.verb === "cancel") {
      const row = this.rows(conversation).find(item => item.messageId === messageId);
      if (row) this.answered(row, answer);
      else if (!discard) {
        // The draft keeps the files the server holds: the record names them, also for a message another device sent.
        const now = this.chat(conversation).records.get(messageId);
        const mine = was ?? (record && record.state !== "cancelled" ? { messageId, conversation, createdAt: record.acceptedAt, content: record.input as Content, settings: null, intent: "run" as const, draft: null, pick: null, files: [] } : null);
        if (mine) this.port.back(now ? { ...mine, content: now.input as Content, files: [] } : mine, "");
      }
    }
    await this.read(conversation);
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
