package sh.zuse.core

import kotlin.test.*
import kotlinx.coroutines.runBlocking
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer

class AccountWorkspaceTests {
    private val acme = AccountWorkspace("org_acme", "Acme", "admin")
    private val beta = AccountWorkspace("org_beta", "Beta", "member")
    private val books = AccountWorkspace("org_books", "Books", "billing")

    @Test
    fun `the choice keeps the pick, then personal, then the first`() {
        val personal = AccountWorkspace.Personal
        assertEquals(beta, AccountWorkspace.choose(listOf(personal, acme, beta), "org_beta"))
        assertEquals(personal, AccountWorkspace.choose(listOf(acme, personal), null))
        // The personal space is no longer listed once it has moved into a workspace.
        assertEquals(acme, AccountWorkspace.choose(listOf(books, acme), "personal"))
        assertEquals(beta, AccountWorkspace.choose(listOf(beta), "org_gone"))
        assertEquals(personal, AccountWorkspace.choose(listOf(books), "org_books"))
        assertEquals(personal, AccountWorkspace.choose(emptyList(), null))
    }

    @Test
    fun `identity keeps what was saved for the personal space`() {
        val account = "https://api.test|user_1|personal"
        assertEquals(account, AccountWorkspace.identity(account, AccountWorkspace.Personal))
        assertEquals("https://api.test|user_1|org_acme", AccountWorkspace.identity(account, acme))
        assertEquals("signed-out", AccountWorkspace.identity("signed-out", acme))
    }

    @Test
    fun `workspaces are listed for the account, the personal space included`(): Unit = runBlocking {
        val server = MockWebServer()
        server.enqueue(
            MockResponse().setBody(
                """{"available":true,"workspaces":[{"id":"personal","name":null,"role":"owner","membershipId":null,"legacy":true},{"id":"org_acme","name":"Acme","role":"admin","membershipId":"om","billingRequired":false}]}"""
            )
        )
        server.enqueue(MockResponse().setBody("{}"))
        server.start()
        try {
            val cloud =
                CloudClient("http://127.0.0.1:${server.port}", { "account" }, allowLoopbackHttp = true, organizationId = "org_x")
            assertEquals(listOf(AccountWorkspace.Personal, acme), cloud.accountWorkspaces())
            val request = server.takeRequest()
            assertEquals("/v1/workspaces?includePersonal=true", request.path)
            assertNull(request.getHeader("x-zuse-workspace"))
            assertFailsWith<ClientException> { cloud.accountWorkspaces() }
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun `shared chats limit what the list offers`() {
        fun chat(sharing: String, state: String = "ready") =
            CloudClient.chats(
                    listOf(
                        WireJson.parseToJsonElement(
                            """{"workspaceId":"w","projectId":"p","chatId":"c","initialSessionId":"s","state":"$state","sharing":$sharing}"""
                        )
                    ),
                    null,
                    CloudChatScope.All,
                )
                .single()
        val view = chat("""{"audience":"organization","yourPermission":"view","creatorDisplayName":"Ada","canManage":false}""")
        assertTrue(view.availableActions.isEmpty())
        assertEquals("View only. Ada shared this chat with you.", view.viewOnlyNote)
        val edit = chat("""{"yourPermission":"edit","creatorDisplayName":null,"canManage":false}""")
        assertEquals(listOf(CloudWorkspaceAction.Pause), edit.availableActions)
        assertNull(edit.viewOnlyNote)
        assertTrue(chat("""{"yourPermission":"edit","canManage":false}""", "archived").availableActions.isEmpty())
        // Older servers send nothing, and an unknown shape doesn't hide the list.
        assertEquals(listOf(CloudWorkspaceAction.Pause, CloudWorkspaceAction.Archive), chat("null").availableActions)
        assertNull(chat("""{"audience":7}""").sharing)
    }
}
