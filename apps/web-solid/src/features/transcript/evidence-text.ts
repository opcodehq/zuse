// What a finished turn's evidence says, in words. The engine decides what is true; this only phrases it.

export interface TestCounts { passed: number; failed: number; skipped?: number }

export interface EvidenceRun {
  id: string;
  command: string;
  kind: "tests" | "command";
  status: "passed" | "failed" | "background" | "unfinished" | "unknown";
  exitCode?: number;
  tests?: TestCounts;
  attempts: number;
  output?: string;
  outputRef?: string;
  outputBytes?: number;
}

export interface EvidenceImage { id: string; path: string; name: string; mimeType: string; capture?: boolean }

export interface TurnEvidence {
  entryId: string;
  outcome: "testsPassed" | "testsFailed" | "testsUnfinished" | "testsUnknown" | "noTests" | "nothingRan" | "commandsOnly" | "imagesOnly" | "unknown" | (string & {});
  tests?: TestCounts;
  runs: EvidenceRun[];
  lookups?: number;
  changedFiles?: number;
  editedAfterTests?: boolean;
  images?: EvidenceImage[];
}

const count = (n: number, one: string) => `${n} ${n === 1 ? one : `${one}s`}`;

/** The block's one line, or null when only images are worth showing. */
export function evidenceSummary(evidence: TurnEvidence): string | null {
  const commands = evidence.runs.filter((run) => run.kind === "command");
  const failed = commands.filter((run) => run.status === "failed").length;
  const tests = evidence.tests;
  const said: string[] = [];
  switch (evidence.outcome) {
    case "testsPassed":
      said.push(tests?.passed ? `${count(tests.passed, "test")} passed` : "Tests passed");
      break;
    case "testsFailed":
      // With only failures counted, the total is not known.
      said.push(!tests?.failed ? "Tests failed" : tests.passed ? `${tests.failed} of ${count(tests.failed + tests.passed, "test")} failed` : `${count(tests.failed, "test")} failed`);
      break;
    case "testsUnfinished":
      said.push("Tests did not finish");
      break;
    case "testsUnknown":
      said.push("Test result unknown");
      break;
    case "nothingRan":
      return "No tests or commands ran";
    default:
      if (commands.length) said.push(`Ran ${count(commands.length, "command")}`);
      else if (evidence.outcome === "noTests") return "No tests ran";
      else return null;
  }
  if (failed) said.push(commands.length === 1 ? "command failed" : `${failed} of ${commands.length} commands failed`);
  if (evidence.outcome === "noTests") said.push("no tests");
  if (evidence.editedAfterTests) said.push("files changed after the tests ran");
  return said.join(" · ");
}

/** How one command ended, for the end of its row. */
export function runNote(run: EvidenceRun): string {
  const said: string[] = [];
  const { failed = 0, passed = 0, skipped = 0 } = run.tests ?? {};
  if (failed) said.push(`${failed} failed`);
  if (passed) said.push(`${passed} passed`);
  if (skipped) said.push(`${skipped} skipped`);
  if (run.status === "failed" && !failed) said.push(run.exitCode ? `Exit code ${run.exitCode}` : "Failed");
  else if (run.status === "background") said.push("Still running");
  else if (run.status === "unfinished") said.push("Did not finish");
  else if (run.status === "unknown") said.push("Result unknown");
  else if (!said.length) said.push(run.kind === "command" ? "Done" : run.tests ? "No tests ran" : "Passed");
  if (run.attempts > 1) said.push(`ran ${run.attempts} times`);
  return said.join(" · ");
}

export const lookupsNote = (n: number) => `${count(n, "command")} only read files`;

/** What each picture is called. Ones that would share a name are numbered in the order they were taken. */
export function imageNames(images: readonly EvidenceImage[]): string[] {
  const names = images.map((image) => image.name || "Screenshot");
  return names.map((name, ix) => (names.filter((other) => other === name).length > 1 ? `${name} ${names.slice(0, ix + 1).filter((other) => other === name).length}` : name));
}

/** In the id of a picture a tool returned beside its answer, such as a screenshot. The engine's `RESULT_IMAGE`. */
export const isCapture = (id: string) => id.includes(":image-result");
