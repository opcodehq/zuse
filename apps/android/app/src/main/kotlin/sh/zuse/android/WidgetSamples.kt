package sh.zuse.android

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import sh.zuse.core.*

/** Made-up widgets for the debug preview, as an agent saves them, and chats for Settings. */
internal object WidgetSamples {
    /** The first [count] of three running chats. */
    fun chats(now: Long, count: Int = 3): ProgressPicture {
        fun chat(
            title: String,
            state: ProgressState,
            minutes: Int,
            agent: String,
            done: Int,
            steps: List<String>,
            added: Int,
            removed: Int,
            files: Int,
        ): ProgressChat {
            val began = now - minutes * 60_000L
            val run = ProgressRun(began, agent, "editing", steps.size, done, 0, added, removed, files)
            return ProgressChat("preview-$title", state, began, title, run, steps.take(5).joinToString("\n"))
        }
        val search =
            chat(
                "Speed up search", ProgressState.Working, 4, "codex", 2,
                listOf("Find the slow query", "Add an index", "Run the tests", "Update the docs", "Open a pull request"),
                248, 31, 6,
            )
        val settings =
            chat(
                "Settings page", ProgressState.Waiting, 1, "claude-code", 3,
                listOf("Read the page", "Move the menu", "Pick the icons", "Check on a phone", "Run the tests"),
                96, 40, 4,
            )
        val notes =
            chat(
                "Release notes", ProgressState.Working, 12, "cursor", 1,
                listOf("Read the changes", "Write a draft", "Sort by area", "Add pictures", "Check links", "Save"),
                12, 0, 1,
            )
        val chats = if (count == 1) listOf(search) else listOf(settings, search, notes).take(count)
        val waiting = chats.count { it.state == ProgressState.Waiting }
        return ProgressPicture(chats, chats.size - waiting, waiting)
    }

    private val now = System.currentTimeMillis()

    val widgets: List<JsonObject> =
        listOf(
                """
                {
                  "id": "widget-1",
                  "title": "Open pull requests",
                  "chatId": "preview-session",
                  "updatedAt": ${now - 4 * 60_000L},
                  "items": [
                    {
                      "type": "row",
                      "items": [
                        {
                          "type": "number",
                          "value": "4",
                          "label": "Open"
                        },
                        {
                          "type": "number",
                          "value": "1",
                          "label": "Failed",
                          "tone": "bad"
                        },
                        {
                          "type": "number",
                          "value": "2",
                          "label": "To review"
                        }
                      ]
                    },
                    {
                      "type": "list",
                      "items": [
                        {
                          "text": "Fix the login page",
                          "detail": "Checks failed",
                          "tone": "bad",
                          "link": "https://example.com/pulls/41"
                        },
                        {
                          "text": "Add dark mode to the charts",
                          "detail": "Approved",
                          "tone": "good",
                          "link": "https://example.com/pulls/38"
                        },
                        {
                          "text": "Update the setup guide",
                          "detail": "In review",
                          "link": "https://example.com/pulls/35"
                        }
                      ]
                    },
                    {
                      "type": "button",
                      "label": "Open all",
                      "link": "https://example.com/pulls"
                    }
                  ]
                }
                """,
                """
                {
                  "id": "widget-2",
                  "title": "Release 2.4",
                  "chatId": "preview-session",
                  "updatedAt": ${now - 50 * 60_000L},
                  "items": [
                    {
                      "type": "text",
                      "text": "Ships on Friday",
                      "style": "title"
                    },
                    {
                      "type": "gauge",
                      "label": "Tests",
                      "value": 0.92,
                      "text": "184 of 200",
                      "tone": "good"
                    },
                    {
                      "type": "gauge",
                      "label": "Translations",
                      "value": 0.6
                    },
                    {
                      "type": "list",
                      "items": [
                        {
                          "text": "Write the release notes",
                          "done": true
                        },
                        {
                          "text": "Ask design for the pictures",
                          "done": false
                        }
                      ]
                    },
                    {
                      "type": "button",
                      "label": "Ask about it"
                    }
                  ]
                }
                """,
            )
            .map { WireJson.parseToJsonElement(it).jsonObject }

    /** A chat that asked for the first one. */
    fun messages(session: String): List<Message> =
        listOf(
            Message(
                "ask",
                session,
                "user",
                obj("_tag" to "text".json(), "text" to "Make me a widget with my open pull requests".json()),
            ),
            Message(
                "widget",
                session,
                "assistant",
                obj("_tag" to "ui_spec".json(), "spec" to "root = PhoneWidget(${widgets[0].toString().json()})".json()),
            ),
        )
}
