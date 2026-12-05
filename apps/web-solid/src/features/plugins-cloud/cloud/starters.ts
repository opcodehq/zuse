// Starter tasks offered under the composer until an account has run its first task.
export interface Starter { id: string; group: string; icon: string; title: string; description: string; result: "Write-up" | "Pull request"; prompt: string }
export const STARTERS: Starter[] = [
  {
    id: "explain", group: "Understand the code", icon: "folder-tree", title: "Explain this repository", result: "Write-up",
    description: "Maps the layout, entry points and build tooling, and lists the files to read first.",
    prompt: "Give me a tour of this repository: the languages and frameworks it uses, what each top-level directory is for, the main entry points, and the files a new contributor should read first. Write it up here and don't change any files.",
  },
  {
    id: "tests", group: "Understand the code", icon: "checklist", title: "Review the test suite", result: "Write-up",
    description: "Runs the tests, then reports what fails, what's slow, and what's untested.",
    prompt: "Run this repository's test suite. Report which tests fail and why, which are slowest, and which important areas have no tests. Write it up here and don't change any files.",
  },
  {
    id: "bug", group: "Make a change", icon: "danger-triangle", title: "Fix a real bug", result: "Pull request",
    description: "Finds a bug it can reproduce, fixes it, and adds a test that proves the fix.",
    prompt: "Find one real bug in this repository that you can reproduce. Fix it with the smallest change that works, add a test that fails before the fix and passes after, and open a pull request explaining the bug.",
  },
  {
    id: "readme", group: "Make a change", icon: "document", title: "Bring the README up to date", result: "Pull request",
    description: "Checks the setup and usage instructions against the code and corrects what drifted.",
    prompt: "Compare the README's setup and usage instructions with how the code actually works today. Correct anything out of date or missing, verify each command you document, and open a pull request.",
  },
  {
    id: "coverage", group: "Make a change", icon: "check-circle", title: "Add tests where they matter", result: "Pull request",
    description: "Picks an important module with no tests and covers it with focused ones.",
    prompt: "Find the most important module in this repository that has little or no test coverage. Add focused tests for its key behavior using the project's existing test setup, make sure they pass, and open a pull request.",
  },
  {
    id: "cleanup", group: "Make a change", icon: "trash-bin-minimalistic", title: "Remove unused code", result: "Pull request",
    description: "Deletes dead code and unused dependencies, then runs the checks to confirm.",
    prompt: "Find code and dependencies in this repository that nothing uses. Remove them, run the build and tests to confirm nothing breaks, and open a pull request listing what was removed.",
  },
];
