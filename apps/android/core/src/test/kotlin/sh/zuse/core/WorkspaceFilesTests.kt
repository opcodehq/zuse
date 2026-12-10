package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class WorkspaceFilesTests {
    private fun entry(path: String, folder: Boolean = false) =
        WorkspaceFileEntry(path, kind = if (folder) WorkspaceFileEntry.Kind.Directory else WorkspaceFileEntry.Kind.File)

    @Test
    fun `folders come first, then files by name ignoring case`() {
        val sorted = FileTree.sorted(listOf(entry("b.kt"), entry("src", true), entry("A.md"), entry("apps", true)))
        assertEquals(listOf("apps", "src", "A.md", "b.kt"), sorted.map { it.name })
    }

    @Test
    fun `open folders show their entries beneath them`() {
        val children =
            mapOf(
                "" to listOf(entry("apps", true), entry("README.md")),
                "apps" to listOf(entry("apps/ios", true), entry("apps/web", true)),
                "apps/ios" to listOf(entry("apps/ios/App.swift")),
            )
        val closed = FileTree.rows(children, emptySet())
        assertEquals(listOf("apps", "README.md"), closed.map { it.id })
        val open = FileTree.rows(children, setOf("apps", "apps/ios"))
        assertEquals(listOf("apps", "apps/ios", "apps/ios/App.swift", "apps/web", "README.md"), open.map { it.id })
        assertEquals(listOf(0, 1, 2, 1, 0), open.map { it.depth })
        // A folder not loaded yet shows nothing under it.
        assertEquals(4, FileTree.rows(children, setOf("apps/web", "apps")).size)
    }

    @Test
    fun `entries read the host's fields and fall back on the path`() {
        val parsed =
            WorkspaceFileEntry.parse(
                Json.parseToJsonElement("""{"path":"apps/ios","kind":"directory","ignored":true}""")
            )
        assertEquals("ios", parsed?.name)
        assertTrue(parsed?.isDirectory == true)
        assertTrue(parsed?.ignored == true)
        assertEquals(
            WorkspaceFileEntry.Kind.File,
            WorkspaceFileEntry.parse(Json.parseToJsonElement("""{"path":"a","kind":"weird"}"""))?.kind,
        )
        assertNull(WorkspaceFileEntry.parse(Json.parseToJsonElement("""{"name":"a"}""")))
    }
}
