//! Passed, failed and skipped counts read from a test runner's own summary.

use std::sync::LazyLock;

use regex::Regex;
use zuse_protocol::turn_evidence::TestCounts;

/// Runners whose summary covers the whole run even when it prints several;
/// the others print one per package or binary, which add up.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Total {
    Sum,
    Last,
}

/// The counts in a test run's output, or `None` when it has no summary this
/// recognises. Never guesses: a run without a summary keeps only its status.
/// All zero means the runner said that it ran nothing.
pub(super) fn read(output: &str) -> Option<TestCounts> {
    let mut sum = TestCounts::default();
    let mut last: Option<TestCounts> = None;
    // Runners that report one number per line.
    let mut listed: Option<TestCounts> = None;
    let mut go: Option<TestCounts> = None;
    let mut unittest: Option<u32> = None;
    let mut found = false;
    let mut go_packages = GoPackages::default();
    for raw in output.lines() {
        let line = ANSI.replace_all(raw, "");
        let line = line.trim_end();
        if let Some((counts, total)) = summary(line) {
            found = true;
            match total {
                Total::Sum => sum.add(counts),
                Total::Last => last = Some(counts),
            }
        } else if let Some(count) = LISTED.captures(line) {
            let n = number(&count[1]);
            let counts = listed.get_or_insert_default();
            match &count[2] {
                "pass" | "passed" | "passing" | "flaky" => counts.passed += n,
                "fail" | "failed" | "failing" => counts.failed += n,
                _ => counts.skipped += n,
            }
        } else if let Some(count) = NODE.captures(line) {
            let n = number(&count[2]);
            let counts = listed.get_or_insert_default();
            match &count[1] {
                "pass" => counts.passed += n,
                "fail" => counts.failed += n,
                _ => counts.skipped += n,
            }
        } else if let Some(result) = GO.captures(line) {
            let counts = go.get_or_insert_default();
            match &result[1] {
                "PASS" => counts.passed += 1,
                "FAIL" => counts.failed += 1,
                _ => counts.skipped += 1,
            }
        } else if GO_EMPTY.is_match(line) {
            go_packages.empty = true;
        } else if line.starts_with("ok  \t") || line.starts_with("FAIL\t") {
            go_packages.tested = true;
        } else if let Some(ran) = UNITTEST.captures(line) {
            unittest = Some(number(&ran[1]));
        } else if let Some(ran) = unittest
            && let Some(end) = UNITTEST_END.captures(line)
        {
            let detail = end.get(2).map_or("", |detail| detail.as_str());
            let failed = field(detail, "failures") + field(detail, "errors");
            let skipped = field(detail, "skipped");
            sum.add(TestCounts {
                passed: ran.saturating_sub(failed + skipped),
                failed,
                skipped,
            });
            found = true;
            unittest = None;
        }
    }
    if let Some(last) = last {
        sum.add(last);
    }
    if !found {
        let empty = go_packages.empty && !go_packages.tested;
        sum = listed.or(go).or(empty.then(TestCounts::default))?;
    }
    Some(sum)
}

/// Go without `-v` prints one line per package and no counts.
#[derive(Default)]
struct GoPackages {
    empty: bool,
    tested: bool,
}

/// Whether the output says that something failed, for a run whose exit status
/// was lost.
pub(super) fn reports_failure(output: &str) -> bool {
    output
        .lines()
        .any(|line| FAILURE.is_match(ANSI.replace_all(line, "").trim_start()))
}

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("built-in pattern")
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| pattern(r"\x1b\[[0-9;?]*[A-Za-z]"));
/// Bun ("12 pass"), Playwright ("3 passed (2.1s)") and Mocha ("12 passing").
static LISTED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^\s+(\d+) (pass|passed|passing|flaky|fail|failed|failing|skip|skipped|pending|todo)(?: \(.*\))?$",
    )
});
/// Node's test runner: "# pass 3" or "ℹ pass 3".
static NODE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(?:#|ℹ) (pass|fail|skipped|todo) (\d+)$"));
/// `go test -v`; nested subtests are indented and belong to their parent.
static GO: LazyLock<Regex> = LazyLock::new(|| pattern(r"^--- (PASS|FAIL|SKIP): "));
static GO_EMPTY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(?:\?|ok) .*\[no test(?:s to run| files)\]$"));
static FAILURE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(?:FAIL(?:ED|URE)?\b|error(?:\[\w+\])?:|npm (?:ERR!|error)|make: \*\*\*)")
});
static UNITTEST: LazyLock<Regex> = LazyLock::new(|| pattern(r"^Ran (\d+) tests? in "));
static UNITTEST_END: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(OK|FAILED)(?: \((.*)\))?$"));
static CARGO: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored"));
static NEXTEST: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^\s*Summary \[.*\] +\d+(?:/\d+)? tests? run: (.*)$"));
/// "=== 3 failed, 40 passed in 1.2s ===", or the same without the rule.
static PYTEST: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(?:=+ )?((?:\d+ [a-z]+(?:, )?)+) in [\d.]+s(?: \([\d:]+\))?(?: =+)?$")
});
/// Jest: "Tests:  1 failed, 40 passed, 41 total". Vitest: "Tests  1 failed | 40 passed (41)".
static JEST: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*Tests:? +(\d+ [a-z]+.*)$"));
static RSPEC: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(\d+) examples?, (\d+) failures?(?:, (\d+) pending)?"));
static PHPUNIT_OK: LazyLock<Regex> = LazyLock::new(|| pattern(r"^OK \((\d+) tests?, "));
static DOTNET: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^\s*(?:Passed|Failed)!\s+- Failed:\s+(\d+), Passed:\s+(\d+), Skipped:\s+(\d+)")
});
/// Maven and PHPUnit both write "Tests: 12, … Failures: 1, Errors: 0".
static TOTALS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(?:\[\w+\] )?Tests(?: run)?: (\d+), (.*)$"));
static XCTEST: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^\s*Executed (\d+) tests?, with (?:(\d+) tests? skipped and )?(\d+) failures?")
});
static CTEST: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^\d+% tests passed, (\d+) tests failed out of (\d+)"));
static COUNTED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(\d+) ([a-z]+)"));

fn number(text: &str) -> u32 {
    text.parse().unwrap_or(0)
}

/// `name=3` or `Name: 3` in a comma list.
fn field(text: &str, name: &str) -> u32 {
    text.split(',')
        .filter_map(|part| part.split_once(['=', ':']))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map_or(0, |(_, value)| {
            let digits: String = value
                .trim()
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            number(&digits)
        })
}

/// "3 failed, 40 passed, 1 xfailed" in any order.
fn counted(text: &str) -> Option<TestCounts> {
    let mut counts = TestCounts::default();
    for part in COUNTED.captures_iter(text) {
        let n = number(&part[1]);
        match &part[2] {
            "passed" | "xpassed" => counts.passed += n,
            "failed" | "error" | "errors" => counts.failed += n,
            "skipped" | "xfailed" | "todo" => counts.skipped += n,
            _ => {}
        }
    }
    (!counts.is_empty()).then_some(counts)
}

/// A line that sums up a run by itself.
fn summary(line: &str) -> Option<(TestCounts, Total)> {
    let counts = |passed, failed, skipped| TestCounts {
        passed,
        failed,
        skipped,
    };
    if let Some(m) = CARGO.captures(line) {
        return Some((
            counts(number(&m[1]), number(&m[2]), number(&m[3])),
            Total::Sum,
        ));
    }
    for summary in [&*NEXTEST, &*PYTEST, &*JEST] {
        if let Some(m) = summary.captures(line)
            && let Some(counts) = counted(&m[1])
        {
            return Some((counts, Total::Sum));
        }
    }
    if let Some(m) = RSPEC.captures(line) {
        let (ran, failed) = (number(&m[1]), number(&m[2]));
        let skipped = m.get(3).map_or(0, |n| number(n.as_str()));
        return Some((
            counts(ran.saturating_sub(failed + skipped), failed, skipped),
            Total::Sum,
        ));
    }
    if let Some(m) = PHPUNIT_OK.captures(line) {
        return Some((counts(number(&m[1]), 0, 0), Total::Sum));
    }
    if let Some(m) = DOTNET.captures(line) {
        return Some((
            counts(number(&m[2]), number(&m[1]), number(&m[3])),
            Total::Sum,
        ));
    }
    if let Some(m) = TOTALS.captures(line) {
        let ran = number(&m[1]);
        let failed = field(&m[2], "failures") + field(&m[2], "errors");
        let skipped = field(&m[2], "skipped");
        return Some((
            counts(ran.saturating_sub(failed + skipped), failed, skipped),
            Total::Last,
        ));
    }
    if let Some(m) = XCTEST.captures(line) {
        let skipped = m.get(2).map_or(0, |n| number(n.as_str()));
        let (ran, failed) = (number(&m[1]), number(&m[3]));
        return Some((
            counts(ran.saturating_sub(failed + skipped), failed, skipped),
            Total::Last,
        ));
    }
    if let Some(m) = CTEST.captures(line) {
        let (failed, ran) = (number(&m[1]), number(&m[2]));
        return Some((counts(ran.saturating_sub(failed), failed, 0), Total::Sum));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(passed: u32, failed: u32, skipped: u32) -> Option<TestCounts> {
        Some(TestCounts {
            passed,
            failed,
            skipped,
        })
    }

    #[test]
    fn each_runner_summary_is_read() {
        for (runner, output, expected) in [
            (
                "cargo, two binaries",
                "running 12 tests\ntest a ... ok\n\ntest result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 3 filtered out; finished in 0.02s\n\ntest result: FAILED. 4 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s\n",
                counts(16, 2, 1),
            ),
            (
                "nextest",
                "     Summary [   0.512s] 13 tests run: 11 passed (1 slow), 2 failed, 4 skipped\n",
                counts(11, 2, 4),
            ),
            (
                "pytest",
                "tests/test_cart.py ..F\n=========== 1 failed, 40 passed, 2 skipped, 3 warnings in 1.24s ===========\n",
                counts(40, 1, 2),
            ),
            ("pytest -q", "...\n3 passed in 0.01s\n", counts(3, 0, 0)),
            (
                "jest",
                "Test Suites: 1 failed, 6 passed, 7 total\nTests:       1 failed, 2 skipped, 40 passed, 43 total\nTime:        2.1 s\n",
                counts(40, 1, 2),
            ),
            (
                "vitest in colour",
                "\u{1b}[2m Test Files \u{1b}[22m \u{1b}[1m\u{1b}[32m3 passed\u{1b}[39m\u{1b}[22m (3)\n\u{1b}[2m      Tests \u{1b}[22m \u{1b}[1m\u{1b}[32m28 passed\u{1b}[39m\u{1b}[22m\u{1b}[2m | \u{1b}[22m\u{1b}[33m1 skipped\u{1b}[39m (29)\n",
                counts(28, 0, 1),
            ),
            (
                "bun",
                "src/a.test.ts:\n\n 12 pass\n 1 skip\n 0 fail\n 30 expect() calls\nRan 13 tests across 2 files. [40.00ms]\n",
                counts(12, 0, 1),
            ),
            (
                "node",
                "ℹ tests 4\nℹ suites 0\nℹ pass 3\nℹ fail 1\nℹ skipped 0\n",
                counts(3, 1, 0),
            ),
            (
                "go -v",
                "=== RUN   TestA\n--- PASS: TestA (0.00s)\n    --- PASS: TestA/sub (0.00s)\n--- FAIL: TestB (0.00s)\nFAIL\n",
                counts(1, 1, 0),
            ),
            (
                "mocha",
                "  12 passing (34ms)\n  2 pending\n  1 failing\n",
                counts(12, 1, 2),
            ),
            (
                "rspec",
                "Finished in 0.1 seconds\n12 examples, 1 failure, 2 pending\n",
                counts(9, 1, 2),
            ),
            (
                "phpunit",
                "Tests: 12, Assertions: 30, Failures: 1, Errors: 1, Skipped: 1.\n",
                counts(9, 2, 1),
            ),
            (
                "unittest",
                "Ran 12 tests in 0.004s\n\nFAILED (failures=1, errors=2)\n",
                counts(9, 3, 0),
            ),
            (
                "dotnet",
                "Failed!  - Failed:     1, Passed:    11, Skipped:     0, Total:    12, Duration: 9 ms\n",
                counts(11, 1, 0),
            ),
            (
                "maven, a class and then the total",
                "[INFO] Tests run: 5, Failures: 0, Errors: 0, Skipped: 0, Time elapsed: 0.1 s\n[INFO] Tests run: 12, Failures: 1, Errors: 0, Skipped: 2\n",
                counts(9, 1, 2),
            ),
            (
                "playwright",
                "  1 failed\n    a.spec.ts:3:1 › opens\n  3 passed (2.1s)\n",
                counts(3, 1, 0),
            ),
            (
                "xctest",
                "Executed 4 tests, with 0 failures (0 unexpected) in 0.1 (0.2) seconds\nExecuted 12 tests, with 1 failure (0 unexpected) in 0.3 (0.4) seconds\n",
                counts(11, 1, 0),
            ),
            (
                "ctest",
                "90% tests passed, 1 tests failed out of 10\n",
                counts(9, 1, 0),
            ),
        ] {
            assert_eq!(read(output), expected, "{runner}");
        }
    }

    #[test]
    fn a_runner_that_ran_nothing_says_zero() {
        for output in [
            "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured\n",
            "?   \texample.com/store\t[no test files]\n",
            "ok  \texample.com/store\t0.012s [no tests to run]\n",
            "ℹ tests 0\nℹ pass 0\nℹ fail 0\n",
        ] {
            assert_eq!(read(output), counts(0, 0, 0), "{output:?}");
        }
        assert_eq!(
            read("ok  \ta\t0.012s\n?   \tb\t[no test files]\n"),
            None,
            "one package was tested, without counts"
        );
    }

    #[test]
    fn output_without_a_summary_has_no_counts() {
        for output in [
            "",
            "ok  \texample.com/store\t0.012s\n",
            "error[E0425]: cannot find value `x` in this scope\n",
            "3 files changed, 40 insertions(+)\nBuilt in 1.2s\n",
        ] {
            assert_eq!(read(output), None, "{output:?}");
        }
    }
}
