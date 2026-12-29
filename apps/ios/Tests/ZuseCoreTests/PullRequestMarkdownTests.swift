import Foundation
import Testing

@testable import ZuseCore

@Test func htmlBecomesMarkdownAndCodeIsKept() {
  let body = """
    <!-- state: 1 -->
    Uses <b>bold</b> and <a href="https://x.dev">a link</a>.
    ```html
    <b>kept</b> <!-- kept -->
    ```
    Write `<details>` and <code>&lt;br&gt;</code> &amp; more
    """
  #expect(
    PullRequestMarkdown.blocks(body) == [
      .markdown(
        """
        Uses **bold** and [a link](https://x.dev).
        ```html
        <b>kept</b> <!-- kept -->
        ```
        Write `<details>` and `<br>` & more
        """)
    ])
}

/// The shape review bots post: a callout holding sections, each wrapped in a definition list.
@Test func quotedSectionsFoldInsideTheirCallout() {
  let body = """
    <!-- auto-generated -->

    > [!WARNING]
    > ## Review limit reached
    >
    > Wait for the limit to reset.
    >
    > <details>
    > <summary><strong>View limit details</strong></summary>
    > <dl>
    > <dd>
    > <br>
    >
    > **Limit details:** All used.
    >
    > <details>
    > <summary><strong><picture><source media="(prefers-color-scheme: dark)" srcset="https://x.dev/dark.svg"><img src="https://x.dev/cog.svg" width="16" height="16" alt=""></picture> Run configuration</strong></summary>
    > <dl>
    > <dd>
    > <br>
    >
    > - **Plan**: Advanced
    > - **Run ID**: `91b4`
    >
    > </dd>
    > </dl>
    > </details>
    >
    > </dd>
    > </dl>
    > </details>

    <!-- end -->
    - [ ] <!-- {"id":"1"} --> <strong title="Keep fixing">Autofix</strong> · Keep fixing
    """
  #expect(
    PullRequestMarkdown.blocks(body) == [
      .alert(
        .warning,
        content: [
          .markdown("## Review limit reached\n\nWait for the limit to reset."),
          .section(
            title: "View limit details", open: false,
            content: [
              .markdown("**Limit details:** All used."),
              .section(
                title: "Run configuration", open: false,
                content: [.markdown("- **Plan**: Advanced\n- **Run ID**: `91b4`")]),
            ]),
        ]),
      .markdown("☐ **Autofix** · Keep fixing"),
    ])
  #expect(PullRequestMarkdown.firstLine(body) == "Review limit reached")
}

@Test func sectionsReadTheirTitleAndState() {
  let body = """
    Before
    <details open><summary>Walk &amp; <code>through</code></summary>Inside</details>
    After
    - item
      <details>
      <summary>Nested</summary>

      Text
      </details>
    <details>No title</details>
    <details><summary>Unclosed</summary>
    Rest
    """
  #expect(
    PullRequestMarkdown.blocks(body) == [
      .markdown("Before"),
      .section(title: "Walk & `through`", open: true, content: [.markdown("Inside")]),
      .markdown("After\n- item"),
      .section(title: "Nested", open: false, content: [.markdown("Text")]),
      .section(title: "Details", open: false, content: [.markdown("No title")]),
      .section(title: "Unclosed", open: false, content: [.markdown("Rest")]),
    ])
}

@Test func tableRowsStayOnOneLine() {
  let body = """
    ## Deploying with &nbsp;<a href="https://x.dev"><img alt="Logo" src="https://x.dev/i.svg" width="16"></a> &nbsp;Workers
    | Status | Preview |
    | -|-|
    | Done <br>[Logs](https://x.dev/logs) | <a href='https://x.dev/a'>Commit</a><br><br><a href='https://x.dev/b'>Branch</a> |
    """
  #expect(
    PullRequestMarkdown.blocks(body) == [
      .markdown(
        """
        ## Deploying with Workers
        | Status | Preview |
        | -|-|
        | Done [Logs](https://x.dev/logs) | [Commit](https://x.dev/a) [Branch](https://x.dev/b) |
        """)
    ])
}

@Test func tasksShowABoxInsteadOfABullet() {
  let body = "Plan\n- [ ] One\n- [x] Two\n  - [ ] Inside\n- Three\n\n`- [ ]`"
  #expect(
    PullRequestMarkdown.blocks(body) == [
      .markdown(
        "Plan\n\n☐ One  \n☑\u{FE0E} Two  \n  - ☐ Inside\n\n- Three\n\n`- [ ]`")
    ])
}

@Test func plainQuotesStayMarkdown() {
  let body = "Reply\n\n> one<br>two\n> <!-- a\n> b -->\n> three\n\nThanks"
  #expect(
    PullRequestMarkdown.blocks(body) == [
      .markdown("Reply\n\n> one  \n> two\n>\n> three\n\nThanks")
    ])
}

@Test func htmlLayoutReadsAsParagraphsAndLists() {
  let body = """
    <div align="center">
        <h1>
          <img src="https://x.dev/logo.png" alt="Atlas" width="200">
        </h1>
        <p>First</p><p>Second</p>
    </div>
    <ul>
      <li>One</li>
      <li><b>Two </b>more</li>
    </ul>
    """
  #expect(
    PullRequestMarkdown.blocks(body) == [
      .markdown("# Atlas\n\nFirst\n\nSecond\n\n- One\n- **Two** more")
    ])
}

@Test func deeplyNestedBodiesAreBounded() {
  let quotes = String(repeating: "> ", count: 5_000) + "end"
  #expect(!PullRequestMarkdown.blocks(quotes).isEmpty)
  let sections = String(repeating: "<details>\n", count: 5_000) + "end"
  #expect(PullRequestMarkdown.firstLine(sections) == "Details")
}
