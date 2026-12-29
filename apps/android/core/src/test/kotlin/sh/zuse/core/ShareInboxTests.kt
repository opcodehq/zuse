package sh.zuse.core

import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import kotlin.io.path.createTempDirectory
import kotlin.test.*
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking

class ShareInboxTests {
    private val directory: File = createTempDirectory("shares").toFile()

    @AfterTest fun clean() = assertTrue(directory.deleteRecursively())

    private fun offer(name: String, bytes: ByteArray) =
        ShareInbox.Offer(name, "application/octet-stream") { ByteArrayInputStream(bytes) }

    /** What the next launch of the app finds. */
    private fun relaunched() = ShareInbox(directory).also { runBlocking { it.load() } }.shares.value

    @Test
    fun `a share waits across launches until a chat has all of it`() = runBlocking {
        val inbox = ShareInbox(directory)
        val share = inbox.receive("Look at this", listOf(offer("log.txt", byteArrayOf(1, 2, 3))))
        assertEquals(listOf(share), relaunched())
        assertEquals(3, share.files.single().bytes)
        assertContentEquals(byteArrayOf(1, 2, 3), inbox.file(share.id, share.files.single().id).readBytes())

        inbox.aim(share.id, "chat-1")
        inbox.textTaken(share.id)
        val rest = relaunched().single()
        assertEquals("chat-1", rest.target)
        assertEquals("", rest.text)
        inbox.fileTaken(share.id, share.files.single().id)
        assertEquals(emptyList(), relaunched())
        assertEquals(0, directory.listFiles()!!.size)
    }

    @Test
    fun `one unreadable file leaves the text and the other files`() = runBlocking {
        val broken =
            ShareInbox.Offer("video.mov", "video/quicktime") {
                object : InputStream() {
                    override fun read(): Int = throw IOException("gone")
                }
            }
        val share = ShareInbox(directory).receive("Both", listOf(broken, offer("a.txt", byteArrayOf(1))))
        assertEquals("Both", share.text)
        assertEquals(ShareInbox.LOST, share.files[0].problem)
        assertFalse(share.files[0].ready)
        assertTrue(share.files[1].ready)
        assertFalse(share.arriving)
    }

    @Test
    fun `a share cut short while copying keeps what arrived`() = runBlocking {
        val copying = CompletableDeferred<Unit>()
        val endless =
            ShareInbox.Offer("backup.zip", "application/zip") {
                object : InputStream() {
                    override fun read(): Int = 0

                    override fun read(b: ByteArray, off: Int, len: Int): Int {
                        copying.complete(Unit)
                        Thread.sleep(1)
                        return 1
                    }
                }
            }
        val inbox = ShareInbox(directory)
        val job = launch(Dispatchers.IO) { inbox.receive("Notes", listOf(offer("a.txt", byteArrayOf(1)), endless)) }
        copying.await()
        assertTrue(inbox.shares.value.single().arriving)
        // The app ends here: nothing after this line of the first launch runs.
        val unfinished = relaunched().single()
        assertEquals(ShareInbox.LOST, unfinished.files[1].problem)
        job.cancelAndJoin()
        assertFalse(inbox.shares.value.single().arriving)

        val kept = relaunched().single()
        assertEquals("Notes", kept.text)
        assertTrue(kept.files[0].ready)
        assertEquals(ShareInbox.LOST, kept.files[1].problem)
    }

    @Test
    fun `an unreadable record is dropped and the rest still load`() = runBlocking {
        val share = ShareInbox(directory).receive("Fine", emptyList())
        directory.resolve("broken").apply { mkdirs() }.resolve("share.json").writeText("{")
        assertEquals(listOf(share), relaunched())
    }

    @Test
    fun `a page's title goes above its link and nothing is said twice`() {
        assertEquals("Release notes\nhttps://zuse.sh/x", SharedText.compose("Release notes", "https://zuse.sh/x"))
        assertEquals("Subject\n\nBody of it", SharedText.compose("Subject", " Body of it "))
        assertEquals("Note: buy milk", SharedText.compose("buy milk", "Note: buy milk"))
        assertEquals("Only a title", SharedText.compose("Only a title", null))
        assertEquals("", SharedText.compose(null, "  "))
    }

    @Test
    fun `shared text goes after what is already written`() {
        assertEquals("https://zuse.sh", SharedText.append("", "https://zuse.sh"))
        assertEquals("Fix this:\n\nhttps://zuse.sh", SharedText.append("Fix this: ", "https://zuse.sh"))
        assertEquals("Fix this", SharedText.append("Fix this", ""))
    }
}
