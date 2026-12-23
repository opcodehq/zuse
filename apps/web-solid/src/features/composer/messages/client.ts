// Sends, acts on and follows the messages of one cloud conversation. The app hands a message over once and shows what
// `view` says; versions, retries, command ids and lost replies stay in here (internal-docs/foundation/one-message-pipeline.md).
import { actRequest, messageRequest, readHistory, readReceipt, saysNothing, type Input, type Intent, type MessageRecord, type Refusal, type Request, type RunSelection, type SettingsPick, type SettingsView, type Verb } from "./contract";
import { isSteer, lostCommands, olderRecords, olderRequest, reviewRequest, steerQueued, type OlderRecord } from "./older";

// crates/protocol/src/message_budget.rs
const ATTEMPT_MS = 20_000;
/** Time spent online without an answer before a message shows as not sent. Time offline never counts. */
const CONFIRM_MS = 60_000;
export const backoff = (retry: number) => Math.min(500 * 2 ** Math.min(retry - 1, 4), 5_000);

export type Failure =
  /** Final: nothing was admitted. */
  | { kind: "refused"; refusal: Refusal; message: string }
  /** It may or may not have been admitted; the same request is safe. */
  | { kind: "no-answer" }
  /** An older server wants a lost message reviewed first. */
  | { kind: "review" };
export class SendError extends Error {
  constructor(readonly failure: Failure) { super(failure.kind === "refused" ? failure.message : "Couldn't reach the cloud. Try again."); }
}

export interface Port {
  /** The cloud, not the computer: a sleeping or starting computer is online. */
  online(): boolean;
  whenOnline(): Promise<void>;
  history(): Promise<unknown>;
  /** Rejects with a {@link SendError}. */
  command(request: Request): Promise<unknown>;
  /** Null when this app's host can't change settings by themselves; they then go with the next message. */
  pick(pick: SettingsPick): Promise<SettingsView | null>;
  now(): number;
  wait(ms: number): Promise<void>;
  id(): string;
  /** What the conversation runs with now, for a message whose server doesn't say. */
  selection(): RunSelection | null;
  load(): Outgoing[];
  save(messages: Outgoing[]): void;
  /** A refused message leaves the conversation; its text goes back to the person. */
  refused(message: Outgoing, reason: string): void;
  pickRefused(reason: string): void;
  changed(): void;
}

/** A message only this device has. */
export interface Outgoing {
  messageId: string; input: Input; intent: Intent; createdAt: number; state: "sending" | "not-sent";
  /** Fixed by the first attempt, so every attempt is the same request. */
  request?: Request;
}
export interface View {
  /** The server keeps message records: they say what waits and what can be retried. */
  recordsKept: boolean;
  records: MessageRecord[];
  outgoing: Outgoing[];
  settings: SettingsView | null;
  /** Picked here and not confirmed yet. */
  pick: SettingsPick | null;
}

export const applyPick = <T extends { harness: string; model?: string | null; sandbox?: string | null }>(settings: T, pick: SettingsPick | null): T => ({
  ...settings,
  ...(pick?.model ? { payer: undefined, ...pick.model, reasoning: pick.model.reasoning ?? null } : {}),
  ...(pick?.access !== undefined ? { sandbox: pick.access } : {}),
  ...(pick?.plan !== undefined ? { plan: pick.plan } : {}),
});

export class Conversation {
  private records: MessageRecord[] = [];
  private recordsKept: boolean | null = null;
  private outgoing: Outgoing[];
  private settings: SettingsView | null = null;
  private settingsKept = false;
  private pending: SettingsPick | null = null;
  private picking = false;
  private pumping = false;
  private reads = 0;
  private reading: Promise<void> | null = null;
  private readAgain = false;
  /** Taken by the server since the last read began. */
  private taken = new Map<string, { record: MessageRecord; read: number }>();
  /** Commands of an older server that were retried or dismissed here; a read from before can't bring them back. */
  private settled = new Set<string>();
  /** Commands of an older server reviewed only so the next message could run: nobody has dealt with them yet. */
  private superseded = new Set<string>();
  /** What was sent from here, so an older server's Retry repeats its files. */
  private sent = new Map<string, Input>();
  /** The unconfirmed pick each message was written with. */
  private carries = new Map<string, SettingsPick | null>();

  constructor(private readonly sessionId: string, private readonly port: Port) {
    this.outgoing = port.load();
    if (this.outgoing.length) void this.pump();
  }

  view(): View {
    const known = new Set(this.records.map(record => record.messageId));
    return {
      recordsKept: this.recordsKept === true,
      records: [...this.records, ...[...this.taken.values()].map(item => item.record).filter(record => !known.has(record.messageId))],
      outgoing: [...this.outgoing], settings: this.settings, pick: this.pending,
    };
  }
  private changed() { this.port.changed(); }
  private keep() { this.port.save(this.outgoing); this.changed(); }

  // ---- read

  /** Reads the conversation as the server keeps it. A call during a read is answered by one that starts after it. */
  refresh(): Promise<void> {
    if (this.reading) { this.readAgain = true; return this.reading; }
    this.reading = (async () => {
      try {
        do { this.readAgain = false; await this.read(); } while (this.readAgain);
      } finally { this.reading = null; }
    })();
    return this.reading;
  }
  private async read() {
    const mine = ++this.reads;
    const page = await this.port.history();
    if (saysNothing(page)) return;
    const { records, settings, settingsKept } = readHistory(page);
    this.recordsKept = records !== null;
    this.records = records ?? olderRecords(page, this.sessionId, this.settled, this.superseded);
    this.settingsKept = settingsKept;
    if (!settingsKept) this.settings = null;
    else if (settings && settings.revision >= (this.settings?.revision ?? 0)) this.settings = settings;
    for (const [id, item] of this.taken) if (item.read < mine) this.taken.delete(id);
    // The answer was lost, the message was not.
    const known = new Set(this.records.map(record => record.messageId));
    const left = this.outgoing.filter(message => !known.has(message.messageId));
    if (left.length !== this.outgoing.length) { this.outgoing = left; this.port.save(left); }
    this.changed();
    void this.savePick();
  }

  // ---- send

  /** Takes the message and returns; sending goes on by itself. An id already used is the same message. */
  send(input: Input, intent: Intent, messageId = this.port.id()): string {
    if (this.outgoing.some(message => message.messageId === messageId)) return messageId;
    this.carries.set(messageId, this.pending);
    this.outgoing = [...this.outgoing, { messageId, input, intent, createdAt: this.port.now(), state: "sending" }];
    this.keep();
    void this.pump();
    return messageId;
  }
  /** Sends a message that got no answer again, as the same message. */
  sendAgain(messageId: string) {
    this.outgoing = this.outgoing.map(message => (message.messageId === messageId ? { ...message, state: "sending" } : message));
    this.keep();
    void this.pump();
  }
  /** Forgets a message that was not sent, and returns it. */
  forget(messageId: string): Outgoing | null {
    const found = this.outgoing.find(message => message.messageId === messageId && message.state === "not-sent") ?? null;
    if (found) { this.outgoing = this.outgoing.filter(message => message !== found); this.keep(); }
    return found;
  }
  private change(messageId: string, change: Partial<Outgoing>) {
    this.outgoing = this.outgoing.map(message => (message.messageId === messageId ? { ...message, ...change } : message));
  }
  private drop(messageId: string) {
    this.carries.delete(messageId);
    this.outgoing = this.outgoing.filter(message => message.messageId !== messageId);
    this.keep();
  }
  /** One at a time, so messages arrive in the order they were written. */
  private async pump() {
    if (this.pumping) return;
    this.pumping = true;
    try {
      for (let next; (next = this.outgoing.find(message => message.state === "sending")); ) await this.deliver(next);
    } finally { this.pumping = false; }
  }
  private async deliver(message: Outgoing) {
    const { messageId, input, intent } = message;
    let request = message.request;
    if (!request) {
      if (this.recordsKept === null && this.port.online()) await this.refresh().catch(() => {});
      request = (this.recordsKept ? messageRequest : olderRequest)(this.sessionId, messageId, input, intent);
      this.fix(messageId, request);
    }
    try {
      let reply: unknown;
      try { reply = await this.insist(request, messageId); } catch (error) {
        if (!(error instanceof SendError && error.failure.kind === "refused" && isSteer(request))) throw error;
        request = steerQueued(this.sessionId, messageId, input);
        this.fix(messageId, request);
        reply = await this.insist(request, messageId);
      }
      if (reply === ARRIVED) return;
      const receipt = readReceipt(reply);
      this.taken.set(messageId, { read: this.reads, record: {
        messageId, sessionId: this.sessionId, state: receipt?.state ?? "accepted", heldReason: receipt?.heldReason ?? (intent === "queue" ? "turn-running" : undefined),
        waitingForPerson: false, attempt: receipt?.attempt ?? 1, noticeOpen: false, canRetry: false, revision: receipt?.revision ?? 0, acceptedAt: this.port.now(), input,
      } });
      this.sent.set(messageId, input);
      if (this.sent.size > 16) this.sent.delete(this.sent.keys().next().value!);
      // The server records what an accepted message runs with as the conversation's settings.
      if (this.settingsKept && this.carries.get(messageId) === this.pending) this.pending = null;
      this.drop(messageId);
      void this.refresh().catch(() => {});
    } catch (error) {
      const failure = error instanceof SendError ? error.failure : null;
      if (failure?.kind === "refused") {
        this.drop(messageId);
        this.port.refused(message, failure.message);
      } else {
        this.change(messageId, { state: "not-sent" });
        this.keep();
      }
    }
  }
  private fix(messageId: string, request: Request) { this.change(messageId, { request }); this.port.save(this.outgoing); }

  /** The same request until it is answered, for as long as a message gets. */
  private async insist(request: Request, messageId?: string): Promise<unknown> {
    let spent = 0;
    let retries = 0;
    let reviewed = false;
    for (;;) {
      if (!this.port.online()) await this.port.whenOnline();
      // A read said the server has it, whatever happened to the answer.
      if (messageId && !this.outgoing.some(message => message.messageId === messageId)) return ARRIVED;
      const started = this.port.now();
      try {
        return await Promise.race([this.port.command(request), this.port.wait(ATTEMPT_MS).then(() => { throw new SendError({ kind: "no-answer" }); })]);
      } catch (error) {
        const failure: Failure = error instanceof SendError ? error.failure : { kind: "no-answer" };
        if (failure.kind === "refused") throw error;
        if (failure.kind === "review" && !reviewed) {
          reviewed = true;
          if (await this.reviewLost().then(() => true, () => false)) continue;
        }
        const wait = backoff(++retries);
        if (this.port.online()) spent += this.port.now() - started + wait;
        if (spent >= CONFIRM_MS) throw new SendError({ kind: "no-answer" });
        await this.port.wait(wait);
      }
    }
  }
  /** A chat is never blocked by a message that got lost: an older server is told it was seen. */
  private async reviewLost() {
    for (const command of lostCommands(await this.port.history())) {
      await this.port.command(reviewRequest(this.sessionId, command));
      this.superseded.add(command);
    }
  }

  // ---- act

  /**
   * Retry, dismiss, remove, edit, move, send now or join the running turn. Rejects with the words to show. Returns the
   * text of a dismissed message that no chat keeps, unless it was answered: it goes back to the person.
   */
  async act(messageId: string, verb: Verb): Promise<string | null> {
    const record = this.view().records.find(item => item.messageId === messageId);
    if (!record) throw new Error("This message is no longer available.");
    if (!this.recordsKept) return this.actOlder(record as OlderRecord, verb);
    try {
      await this.insist(actRequest(this.port.id(), record, verb));
    } catch (error) {
      if (!(error instanceof SendError && error.failure.kind === "refused" && error.failure.refusal.reason === "message-changed")) throw error;
      await this.refresh();
      const now = this.records.find(item => item.messageId === messageId);
      // Changed by somebody else meanwhile. An edit is never put over theirs; everything else still means the same.
      if (!now || now.revision === record.revision || verb.verb === "edit" || !(now.position !== undefined || (verb.verb === "retry" && now.canRetry))) throw error;
      await this.insist(actRequest(this.port.id(), now, verb));
    } finally {
      await this.refresh().catch(() => {});
    }
    return null;
  }
  private async actOlder(record: OlderRecord, verb: Verb): Promise<string | null> {
    if (verb.verb !== "retry" && verb.verb !== "dismiss") throw new Error("This message can't be changed any more.");
    const input = { ...(this.sent.get(record.messageId) ?? record.input) };
    // Asked before the review: after it nothing holds the message any more.
    if (verb.verb === "retry" && !(input.runSelection ??= this.port.selection() ?? undefined)) throw new Error("Choose a model for this chat first.");
    const lost = record.state === "interrupted" && !record.superseded;
    if (lost) await this.insist(reviewRequest(this.sessionId, record.commandId));
    this.settled.add(record.commandId);
    this.records = this.records.map(item => (item === record ? { ...item, noticeOpen: false, canRetry: false } : item));
    this.changed();
    // Such a server has no attempts: the message goes again as a new one.
    if (verb.verb === "retry") this.send(input, "run");
    return verb.verb === "dismiss" && lost ? record.input.text : null;
  }

  // ---- settings

  /** Changes what the conversation runs with, for everyone in it. Shown at once; the next message carries it anyway. */
  pick(pick: SettingsPick) {
    this.pending = { ...this.pending, ...pick };
    this.changed();
    void this.savePick();
  }
  /** The conversation already runs with it. */
  settlePick() { if (this.pending) { this.pending = null; this.changed(); } }
  private async savePick() {
    if (this.picking || !this.pending || !this.settingsKept) return;
    this.picking = true;
    try {
      while (this.pending && this.settingsKept) {
        const mine: SettingsPick = this.pending;
        const view = await this.port.pick(mine);
        if (!view) return;
        if (view.revision >= (this.settings?.revision ?? 0)) this.settings = view;
        if (this.pending === mine) this.pending = null;
        this.changed();
      }
    } catch (error) {
      if (error instanceof SendError && error.failure.kind === "refused") {
        this.pending = null;
        this.changed();
        this.port.pickRefused(error.message);
      }
      // Without an answer the pick stays: the next read or message carries it.
    } finally { this.picking = false; }
  }
}
const ARRIVED = Symbol("arrived");
