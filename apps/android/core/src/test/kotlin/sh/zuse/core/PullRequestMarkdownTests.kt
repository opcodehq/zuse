package sh.zuse.core

import kotlin.test.*
import sh.zuse.core.PullRequestBlock.*

// The same bodies as the iPhone's PullRequestMarkdownTests.swift, so both apps read them alike.
class PullRequestMarkdownTests {
    private fun check(body: String, vararg blocks: PullRequestBlock) =
        assertEquals(blocks.toList(), PullRequestMarkdown.blocks(body))

    @Test
    fun `html becomes markdown and code is kept`() =
        check(
            """
            <!-- state: 1 -->
            Uses <b>bold</b> and <a href="https://x.dev">a link</a>.
            ```html
            <b>kept</b> <!-- kept -->
            ```
            Write `<details>` and <code>&lt;br&gt;</code> &amp; more
            """
                .trimIndent(),
            Text(
                """
                Uses **bold** and [a link](https://x.dev).
                ```html
                <b>kept</b> <!-- kept -->
                ```
                Write `<details>` and `<br>` & more
                """
                    .trimIndent()
            ),
        )

    /** The shape review bots post: a callout holding sections, each wrapped in a definition list. */
    @Test
    fun `quoted sections fold inside their callout`() {
        val body =
            """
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
                .trimIndent()
        val run = Section("Run configuration", false, listOf(Text("- **Plan**: Advanced\n- **Run ID**: `91b4`")))
        check(
            body,
            Alert(
                PullRequestAlert.Warning,
                listOf(
                    Text("## Review limit reached\n\nWait for the limit to reset."),
                    Section("View limit details", false, listOf(Text("**Limit details:** All used."), run)),
                ),
            ),
            Text("☐ **Autofix** · Keep fixing"),
        )
        assertEquals("Review limit reached", PullRequestMarkdown.firstLine(body))
    }

    @Test
    fun `sections read their title and state`() =
        check(
            """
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
                .trimIndent(),
            Text("Before"),
            Section("Walk & `through`", true, listOf(Text("Inside"))),
            Text("After\n- item"),
            Section("Nested", false, listOf(Text("Text"))),
            Section("Details", false, listOf(Text("No title"))),
            Section("Unclosed", false, listOf(Text("Rest"))),
        )

    @Test
    fun `table rows stay on one line`() =
        check(
            """
            ## Deploying with &nbsp;<a href="https://x.dev"><img alt="Logo" src="https://x.dev/i.svg" width="16"></a> &nbsp;Workers
            | Status | Preview |
            | -|-|
            | Done <br>[Logs](https://x.dev/logs) | <a href='https://x.dev/a'>Commit</a><br><br><a href='https://x.dev/b'>Branch</a> |
            """
                .trimIndent(),
            Text(
                """
                ## Deploying with Workers
                | Status | Preview |
                | -|-|
                | Done [Logs](https://x.dev/logs) | [Commit](https://x.dev/a) [Branch](https://x.dev/b) |
                """
                    .trimIndent()
            ),
        )

    @Test
    fun `tasks show a box instead of a bullet`() =
        check(
            "Plan\n- [ ] One\n- [x] Two\n  - [ ] Inside\n- Three\n\n`- [ ]`",
            Text("Plan\n\n☐ One  \n☑\uFE0E Two  \n  - ☐ Inside\n\n- Three\n\n`- [ ]`"),
        )

    @Test
    fun `plain quotes stay markdown`() =
        check(
            "Reply\n\n> one<br>two\n> <!-- a\n> b -->\n> three\n\nThanks",
            Text("Reply\n\n> one  \n> two\n>\n> three\n\nThanks"),
        )

    @Test
    fun `html layout reads as paragraphs and lists`() =
        check(
            """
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
                .trimIndent(),
            Text("# Atlas\n\nFirst\n\nSecond\n\n- One\n- **Two** more"),
        )

    @Test
    fun `deeply nested bodies are bounded`() {
        assertTrue(PullRequestMarkdown.blocks("> ".repeat(5_000) + "end").isNotEmpty())
        assertEquals("Details", PullRequestMarkdown.firstLine("<details>\n".repeat(5_000) + "end"))
    }

    @Test
    fun `titles drop their marks`() =
        assertEquals("Walk through docs", PullRequestMarkdown.plainTitle("**Walk** `through` [docs](https://x.dev)"))
}
