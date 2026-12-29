// One pull request's review on this page: what the engine keeps of it, and the text being typed.
// Typing is saved as it happens, so closing the page loses nothing, and only `post` reaches GitHub.
// Mirrors crates/ui/src/pull_request_review.rs.
import { M } from "@/core/methods";
import type { LineCard, Side } from "./placement";
import { DISCONNECTED, DISCONNECTED_SENDING, problemText, type DraftPlace, type PullRequestReview, type ReviewDraft, type ReviewEdit, type ReviewReply, type Verdict } from "./pull-request-review";

/** Typing is saved this long after it pauses, or at once when it is sent. */
const SAVE_AFTER = 300;
const SAVE_AGAIN = 3_000;
/** How long the review may take to show what the engine already answered with. */
const LATEST = 5_000;
const LOOK_AGAIN = 30;

/** What the summary's text is saved as; comments have ids of their own. */
const SUMMARY = "";

/** Lines of the changes someone picked to comment on, and the commits they were shown between. */
export interface PickedLines {
  path: string;
  side: Side;
  startLine: number;
  line: number;
  headRefOid: string;
  baseRefOid: string;
  /** They are gone already, so only the text is kept. */
  misplaced?: boolean;
}

type Place = { kind: "lines"; lines: PickedLines } | { kind: "reply"; threadId: string } | { kind: "kept" };

/** Text on its way to the engine, one request at a time and in order. */
interface Field {
  id: string;
  place: Place;
  /** Being written. One that is done stays only until it is saved. */
  open: boolean;
  text: string;
  saved: string;
  saving: boolean;
  /** Why the engine wouldn't take the text, until it is tried again. */
  refused?: string;
}

export interface DeskHost {
  call(method: string, params: Record<string, unknown>): Promise<ReviewReply | null>;
  /** Whether a failed call never got its answer, so it may have worked. */
  unanswered(error: unknown): boolean;
  /** Something the page shows changed. */
  changed(): void;
  /** Something on GitHub changed, so the page has to be read again. */
  posted(): void;
}

/** Something GitHub was told that this page hasn't read back yet. */
interface Told {
  value: boolean;
  confirmed: boolean;
}

export class ReviewDesk {
  review: PullRequestReview | null = null;
  verdict: Verdict = "comment";
  private notice: string | null = null;
  private dismissed: string | null = null;
  /** The newest revision the engine answered with, which the watch may not have shown yet. */
  private revision = 0;
  private fields: Field[] = [];
  private summaryField: Field = { id: SUMMARY, place: { kind: "kept" }, open: true, text: "", saved: "", saving: false };
  /** A press on a button that posts, until its answer: the comment, or `null` for the whole review. */
  private pressed: { id: string | null } | null = null;
  private viewedFiles = new Map<string, Told>();
  private resolvedThreads = new Map<string, Told>();
  private waiting = new Set<() => void>();
  private hurry = false;

  constructor(
    private readonly host: DeskHost,
    private readonly newId: () => string = () => crypto.randomUUID(),
  ) {}

  accept(review: PullRequestReview) {
    // A frame from before the last answer still says what was saved then.
    const before = this.review;
    this.review = review;
    this.revision = Math.max(this.revision, review.revision);
    for (const [path, told] of this.viewedFiles) if (told.confirmed) this.viewedFiles.delete(path);
    for (const field of [...this.fields]) {
      const draft = before?.drafts.find((known) => known.id === field.id);
      if (!draft || this.draft(field.id)) continue;
      this.fields = this.fields.filter((known) => known !== field);
      if (this.isSaved(field)) continue;
      // Sent or deleted from another window while it was being changed here: what was typed since
      // stays, as a comment of its own.
      const id = this.start(placeOf(draft));
      this.notice = null;
      this.type(id, field.text);
      if (draft.misplaced) this.done(id);
    }
    for (const field of [this.summaryField, ...this.fields]) this.catchUp(field);
    if (before && review.sent && before.sent?.at !== review.sent.at) {
      this.verdict = "comment";
      this.host.posted();
    }
    this.host.changed();
  }

  /** Show what the engine has now, when a field holds nothing it doesn't. */
  private catchUp(field: Field) {
    // A frame from before the last answer still says what was saved then.
    if (!this.review || this.review.revision < this.revision || !this.isSaved(field)) return;
    const text = field === this.summaryField ? this.review.summary : this.draft(field.id)?.body;
    if (text !== undefined) field.text = field.saved = text;
  }

  draft(id: string): ReviewDraft | undefined {
    return this.review?.drafts.find((draft) => draft.id === id);
  }

  /** Whether to offer writing a comment at all. */
  get canComment() {
    return !!this.review && !this.review.access?.blocked;
  }

  get summary() {
    return this.summaryField.text;
  }

  isOpen(id: string) {
    return this.fields.some((field) => field.open && field.id === id);
  }

  /** A comment as it reads now, saved or not. */
  text(id: string) {
    return this.fields.find((field) => field.id === id)?.text ?? this.draft(id)?.body ?? "";
  }

  /** What a comment is on: lines of the changes, or the thread it answers. */
  place(id: string): DraftPlace | null {
    const kept = this.draft(id)?.place;
    const place = this.fields.find((known) => known.id === id)?.place;
    if (kept || !place || place.kind === "kept") return kept ?? null;
    return place.kind === "lines" ? { kind: "lines", ...place.lines } : place;
  }

  /** Comments on lines, including ones without any text yet. */
  placed(): LineCard[] {
    if (!this.review) return [];
    const cards = this.review.drafts.flatMap((draft) => (draft.place.kind === "lines" && !draft.misplaced ? [card(draft.id, draft.place)] : []));
    for (const field of this.fresh()) if (field.place.kind === "lines" && !field.place.lines.misplaced) cards.push(card(field.id, field.place.lines));
    return cards;
  }

  /** The reply being written to a thread. */
  replyTo(threadId: string): string | null {
    const field = this.fields.find(({ place }) => place.kind === "reply" && place.threadId === threadId);
    const draft = this.review?.drafts.find(({ place }) => place.kind === "reply" && place.threadId === threadId);
    return field?.id ?? draft?.id ?? null;
  }

  /** Comments that have nowhere to go anymore. */
  get misplaced(): ReviewDraft[] {
    return this.review?.drafts.filter((draft) => draft.misplaced) ?? [];
  }

  /** The comments sending the review would post. */
  get ready(): string[] {
    const kept = this.review?.drafts.filter((draft) => !draft.misplaced) ?? [];
    const fresh = this.fresh().filter(({ place }) => place.kind !== "lines" || !place.lines.misplaced);
    return [...kept, ...fresh].map((entry) => entry.id).filter((id) => this.text(id).trim());
  }

  /** The button of this comment, or of the review for `null`, was pressed and hasn't been answered. */
  isSending(id: string | null) {
    if (this.pressed && (this.pressed.id === id || this.pressed.id === null)) return true;
    const sending = this.review?.sending;
    return !!sending && (!!sending.verdict || (id !== null && sending.drafts.includes(id)));
  }

  get busy() {
    return !!this.pressed || !!this.review?.sending;
  }

  /** What to say didn't work, until it was read or something else happens. */
  get problem(): string | null {
    const kept = this.review?.problem;
    const text = kept ? problemText(kept) : this.notice;
    return text === this.dismissed ? null : text;
  }

  dismiss() {
    this.dismissed = this.problem;
    this.host.changed();
  }

  pick(verdict: Verdict) {
    if (this.busy) return;
    this.verdict = verdict;
    this.host.changed();
  }

  /** Open a field for a comment on these lines. */
  commentOn(lines: PickedLines): string {
    const there = this.fields.find(({ open, place }) => open && place.kind === "lines" && samePlace(place.lines, lines));
    return there?.id ?? this.start({ kind: "lines", lines });
  }

  /** Open the reply to a thread, or the one already started. */
  reply(threadId: string) {
    const id = this.replyTo(threadId);
    if (id) this.change(id);
    else this.start({ kind: "reply", threadId });
  }

  /** Open a comment to change its text. */
  change(id: string) {
    if (this.isSending(id)) return;
    const field = this.fields.find((known) => known.id === id);
    const body = this.text(id);
    if (field) field.open = true;
    else this.fields.push({ id, place: { kind: "kept" }, open: true, text: body, saved: body, saving: false });
    this.host.changed();
  }

  private start(place: Place): string {
    const id = this.newId();
    this.fields.push({ id, place, open: true, text: "", saved: "", saving: false });
    this.host.changed();
    return id;
  }

  type(id: string, text: string) {
    const field = this.field(id);
    if (!field) return;
    field.text = text;
    void this.save(field);
    this.host.changed();
  }

  summarize(text: string) {
    this.type(SUMMARY, text);
  }

  /** Done writing: it stays as a draft, or goes when it says nothing. */
  done(id: string) {
    const field = this.field(id);
    if (!field) return;
    if (!field.text.trim()) return this.discard(id);
    field.open = false;
    this.settle(field);
  }

  discard(id: string) {
    if (this.isSending(id)) return;
    const field = this.fields.find((known) => known.id === id);
    this.fields = this.fields.filter((known) => known !== field);
    if (this.draft(id) || field?.saving || field?.saved) void this.run(this.edit({ kind: "remove", id }));
    this.host.changed();
  }

  moveToSummary(id: string) {
    void this.run(this.edit({ kind: "moveToSummary", id }));
  }

  /** Continue here the review this account started on GitHub. */
  async continueFromGithub() {
    // Its comments are drafts here now, and gone from GitHub.
    if (await this.run(this.host.call(M.IMPORT_PULL_REQUEST_REVIEW, {}))) this.host.posted();
  }

  /** Post one comment, or the whole review for `null`. `headRefOid` is the commit on screen. */
  async post(id: string | null, headRefOid: string) {
    // Pressing again before the answer does nothing.
    if (this.busy) return;
    // What the button said when it was pressed.
    const verdict = this.verdict;
    const words = this.words(id);
    this.pressed = { id };
    this.notice = this.dismissed = null;
    this.host.changed();
    try {
      // What is on screen goes out, not what was saved a moment ago.
      if (!(await this.flush())) return;
      if (!(await this.shown())) {
        this.notice = DISCONNECTED;
        return;
      }
      // Changed somewhere else in the meantime: nobody here has read that yet.
      if (this.words(id) !== words) {
        this.notice = problemText({ kind: "changed" });
        return;
      }
      const what = id === null ? { kind: "review", verdict, revision: this.revision } : { kind: "draft", id };
      await this.run(this.host.call(M.SEND_PULL_REQUEST_REVIEW, { headRefOid, what }), DISCONNECTED_SENDING);
    } finally {
      this.pressed = null;
      this.host.changed();
    }
  }

  /** Wait for the review to show all the engine answered with; whether it does. */
  private async shown() {
    const behind = () => (this.review?.revision ?? 0) < this.revision;
    for (let late = 0; behind() && late < LATEST; late += LOOK_AGAIN) await new Promise((resolve) => setTimeout(resolve, LOOK_AGAIN));
    return !behind();
  }

  /** Everything a press would post: one comment, or the whole review for `null`. */
  private words(id: string | null) {
    return id === null ? JSON.stringify([this.summary, this.ready.map((ready) => this.text(ready))]) : this.text(id);
  }

  resolved(threadId: string): boolean | undefined {
    return this.resolvedThreads.get(threadId)?.value;
  }

  async resolve(threadId: string, resolved: boolean) {
    const told = { value: resolved, confirmed: false };
    this.resolvedThreads.set(threadId, told);
    this.host.changed();
    if (await this.run(this.host.call(M.SET_REVIEW_THREAD_RESOLVED, { threadId, resolved }))) {
      told.confirmed = true;
      this.host.posted();
    } else if (this.resolvedThreads.get(threadId) === told) this.resolvedThreads.delete(threadId);
    this.host.changed();
  }

  /** The page has read the threads again. */
  threadsRead() {
    for (const [id, told] of this.resolvedThreads) if (told.confirmed) this.resolvedThreads.delete(id);
    this.host.changed();
  }

  viewed(path: string): "viewed" | "changed" | undefined {
    const told = this.viewedFiles.get(path);
    return told ? (told.value ? "viewed" : undefined) : this.review?.files?.[path];
  }

  async setViewed(path: string, viewed: boolean) {
    const told = { value: viewed, confirmed: false };
    this.viewedFiles.set(path, told);
    this.host.changed();
    if (await this.run(this.host.call(M.SET_PULL_REQUEST_FILES_VIEWED, { paths: [path], viewed }))) told.confirmed = true;
    // Refused, or the review already says so: it often arrives before the answer.
    if ((!told.confirmed || (this.review?.files?.[path] === "viewed") === viewed) && this.viewedFiles.get(path) === told) this.viewedFiles.delete(path);
    this.host.changed();
  }

  /** Save what was typed in the last moment. Returns whether the engine has it all. */
  async flush(): Promise<boolean> {
    this.hurry = true;
    for (const wake of [...this.waiting]) wake();
    try {
      await Promise.all([this.summaryField, ...this.fields].map((field) => this.save(field)));
    } finally {
      this.hurry = false;
    }
    return [this.summaryField, ...this.fields].every((field) => this.isSaved(field) || (!field.saved && !field.text.trim()));
  }

  /** Comments the engine doesn't know of yet. */
  private fresh() {
    return this.fields.filter((field) => field.place.kind !== "kept" && !this.draft(field.id));
  }

  private field(id: string) {
    return id === SUMMARY ? this.summaryField : this.fields.find((field) => field.id === id);
  }

  private isSaved(field: Field) {
    return !field.saving && field.text === field.saved;
  }

  /** Keep saving one field until what is typed is what is saved. */
  private saves = new Map<Field, Promise<void>>();
  private save(field: Field): Promise<void> {
    const going = this.saves.get(field);
    if (going) return going;
    if (!this.editFor(field)) return Promise.resolve();
    field.saving = true;
    field.refused = undefined;
    const task = this.saveUntilDone(field).finally(() => {
      field.saving = false;
      this.saves.delete(field);
      this.catchUp(field);
      this.settle(field);
    });
    this.saves.set(field, task);
    return task;
  }

  private async saveUntilDone(field: Field) {
    let wait = SAVE_AFTER;
    for (;;) {
      await this.pause(wait);
      const text = field.text;
      const edit = this.known(field) ? this.editFor(field) : null;
      if (!edit) return;
      try {
        const reply = await this.edit(edit);
        this.revision = Math.max(this.revision, reply?.revision ?? 0);
        // Another field may still be refused.
        this.notice = [...this.fields, this.summaryField].find((known) => known.refused)?.refused ?? null;
        field.saved = text;
        wait = SAVE_AFTER;
      } catch (error) {
        // Without its field, the text goes on in another one.
        if (!this.known(field)) return;
        const unanswered = this.host.unanswered(error);
        this.notice = unanswered ? DISCONNECTED : message(error);
        if (!unanswered) field.refused = this.notice;
        this.host.changed();
        // The same text would be refused again, and a press must not wait for a lost computer.
        if (!unanswered || this.hurry) return;
        wait = SAVE_AGAIN;
      }
    }
  }

  private known(field: Field) {
    return field === this.summaryField || this.fields.includes(field);
  }

  private pause(ms: number): Promise<void> {
    if (this.hurry) return Promise.resolve();
    return new Promise((resolve) => {
      const wake = () => {
        clearTimeout(timer);
        this.waiting.delete(wake);
        resolve();
      };
      const timer = setTimeout(wake, ms);
      this.waiting.add(wake);
    });
  }

  /** The change that saves what was typed, or nothing when there is nothing to save. */
  private editFor(field: Field): ReviewEdit | null {
    const { id, text: body, place } = field;
    if (body === field.saved) return null;
    if (id === SUMMARY) return { kind: "summary", body };
    if (field.saved || place.kind === "kept") return { kind: "text", id, body };
    if (!body.trim()) return null;
    return place.kind === "lines" ? { kind: "comment", id, body, ...place.lines } : { kind: "reply", id, body, threadId: place.threadId };
  }

  /** One that is done and saved is only the engine's from here on. */
  private settle(field: Field) {
    if (field !== this.summaryField && !field.open && this.isSaved(field)) this.fields = this.fields.filter((known) => known !== field);
    this.host.changed();
  }

  private edit(edit: ReviewEdit) {
    return this.host.call(M.EDIT_PULL_REQUEST_REVIEW, { edit });
  }

  /** Wait for something whose result arrives with the review; whether it worked. */
  private async run(request: Promise<ReviewReply | null>, disconnected = DISCONNECTED): Promise<boolean> {
    try {
      const reply = await request;
      this.revision = Math.max(this.revision, reply?.revision ?? 0);
      this.notice = reply?.problem ? problemText(reply.problem) : null;
      // It asks to look at them, so they have to be on screen.
      if (reply?.problem?.kind === "newCommits") this.host.posted();
    } catch (error) {
      this.notice = this.host.unanswered(error) ? disconnected : message(error);
    }
    this.host.changed();
    return this.notice === null;
  }
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const samePlace = (a: PickedLines, b: PickedLines) => a.path === b.path && a.side === b.side && a.startLine === b.startLine && a.line === b.line;
const card = (id: string, lines: { path: string; side: Side; startLine: number; line: number }): LineCard => ({ key: `draft:${id}`, path: lines.path, side: lines.side, line: lines.line });

function placeOf({ place, misplaced }: ReviewDraft): Place {
  if (place.kind === "reply") return { kind: "reply", threadId: place.threadId };
  const { path, side, startLine, line, headRefOid = "", baseRefOid = "" } = place;
  return { kind: "lines", lines: { path, side, startLine, line, headRefOid, baseRefOid, ...(misplaced && { misplaced }) } };
}
