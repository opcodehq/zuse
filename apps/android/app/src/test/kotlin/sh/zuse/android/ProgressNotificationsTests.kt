package sh.zuse.android

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.content.Intent
import android.view.View
import android.widget.FrameLayout
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import sh.zuse.core.ProgressChat
import sh.zuse.core.ProgressPicture
import sh.zuse.core.ProgressRun
import sh.zuse.core.ProgressState
import sh.zuse.core.ProgressUpdate

/** What a phone shows of running chats while Zuse is closed. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ProgressNotificationsTests {
    private val app = ApplicationProvider.getApplicationContext<android.app.Application>()
    private val manager = app.getSystemService(NotificationManager::class.java)
    private val now = System.currentTimeMillis()

    @Before
    fun allowed() = shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)

    private fun chat(id: String, state: ProgressState, title: String? = "Fix the login page") =
        ProgressChat(id, state, since = now - 60_000, title = title)

    private fun ProgressChat.planned() =
        copy(run = ProgressRun(now - 90_000, "codex", steps = 3, done = 1), steps = "Read\nEdit\nTest")

    private fun update(vararg chats: ProgressChat, buzz: String? = null, at: Long = now) =
        ProgressUpdate(
            ProgressPicture(
                chats.toList(),
                working = chats.count { it.state == ProgressState.Working },
                waiting = chats.count { it.state == ProgressState.Waiting },
            ),
            at,
            buzz,
        )

    private fun show(update: ProgressUpdate?, alert: Boolean = true) = ProgressNotifications.show(app, update, alert)

    private val running
        get() = manager.activeNotifications.firstOrNull { it.tag == null }?.notification

    private fun alertFor(chat: String) = manager.activeNotifications.firstOrNull { it.tag == chat }?.notification

    private val Notification.title
        get() = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString()

    private val Notification.text
        get() = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()

    @Test
    fun oneChatShowsItsNameAndForHowLongItWorks() {
        assertTrue(show(update(chat("a", ProgressState.Working))))
        val shown = running!!
        assertEquals("Fix the login page", shown.title)
        assertEquals("Working", shown.text)
        assertTrue(shown.extras.getBoolean(Notification.EXTRA_SHOW_CHRONOMETER))
        assertEquals(now - 60_000, shown.`when`)
        assertEquals("zuse://chat/a", shadowOf(shown.contentIntent).savedIntent.dataString)
    }

    @Test
    fun aChatWithAPlanShowsHowFarItIs() {
        show(update(chat("a", ProgressState.Working).planned()))
        val shown = running!!
        assertEquals("Edit", shown.text)
        assertEquals("1 of 3 steps", shown.extras.getCharSequence(Notification.EXTRA_SUB_TEXT).toString())
        assertEquals(1, shown.extras.getInt(Notification.EXTRA_PROGRESS))
        assertEquals(3, shown.extras.getInt(Notification.EXTRA_PROGRESS_MAX))
        assertEquals("1/3", shown.extras.getCharSequence("android.shortCriticalText").toString())
        assertEquals(now - 90_000, shown.`when`)
        // Names stay behind the lock, also those of the steps.
        assertFalse(shown.publicVersion.extras.toString().contains("Edit"))
    }

    @Test
    fun severalChatsShareOneNotification() {
        show(update(chat("a", ProgressState.Waiting), chat("b", ProgressState.Working, "Update the docs").planned()))
        assertEquals(1, manager.activeNotifications.size)
        assertEquals("1 needs you, 1 working", running!!.title)
        assertEquals("Fix the login page: Needs your answer", running!!.text)
        // Opened up, it is the card of the Home Screen.
        val card = running!!.bigContentView.apply(app, FrameLayout(app))
        for (chat in listOf("Fix the login page, Needs your answer", "Update the docs, 1 of 3 steps done, Edit")) {
            val found = arrayListOf<View>()
            card.findViewsWithText(found, chat, View.FIND_VIEWS_WITH_CONTENT_DESCRIPTION)
            assertEquals(chat, 1, found.size)
        }
    }

    /** Android leaves notifications of low importance off the lock screen. */
    @Test
    fun runningChatsReachTheLockScreenWithoutASound() {
        show(update(chat("a", ProgressState.Working)))
        val channel = manager.getNotificationChannel(running!!.channelId)
        assertTrue(channel.importance >= NotificationManager.IMPORTANCE_DEFAULT)
        assertNull(channel.sound)
        assertFalse(channel.shouldVibrate())
    }

    @Test
    fun aLockScreenThatHidesWhatIsPrivateSeesNoNames() {
        val waiting = chat("a", ProgressState.Waiting)
        show(update(waiting, buzz = "a"))
        for (shown in listOf(running!!, alertFor("a")!!)) {
            assertEquals(Notification.VISIBILITY_PRIVATE, shown.visibility)
            assertFalse(shown.publicVersion.title!!.contains("login"))
            assertFalse(shown.publicVersion.text.orEmpty().contains("login"))
        }
    }

    @Test
    fun itEndsWithTheWork() {
        show(update(chat("a", ProgressState.Working)))
        show(update(chat("a", ProgressState.Done), buzz = "a"))
        assertNull(running)
        assertEquals("Run finished", alertFor("a")!!.text)
    }

    @Test
    fun oldNewsIsNotShownAsRunning() {
        show(update(chat("a", ProgressState.Working)))
        assertTrue(running!!.timeoutAfter in 1..ProgressUpdate.STALE_MS)
        show(update(chat("a", ProgressState.Working), at = now - ProgressUpdate.STALE_MS))
        assertNull(running)
    }

    @Test
    fun anAlertLeavesOnceTheQuestionIsAnsweredElsewhere() {
        show(update(chat("a", ProgressState.Waiting), buzz = "a"))
        assertNotNull(alertFor("a"))
        show(update(chat("a", ProgressState.Working)))
        assertNull(alertFor("a"))
    }

    @Test
    fun thereAreNoAlertsWhileZuseIsOnScreen() {
        show(update(chat("a", ProgressState.Waiting), buzz = "a"), alert = false)
        assertNull(alertFor("a"))
        assertNotNull(running)
    }

    @Test
    fun swipedAwayItStaysAwayUntilTheNextRun() {
        show(update(chat("a", ProgressState.Working)))
        ProgressDismissed().onReceive(app, Intent())
        manager.cancelAll()
        show(update(chat("a", ProgressState.Working)))
        assertNull(running)
        show(update(chat("a", ProgressState.Done)))
        show(update(chat("b", ProgressState.Working)))
        assertNotNull(running)
    }

    @Test
    fun signingOutLeavesNothing() {
        show(update(chat("a", ProgressState.Waiting), buzz = "a"))
        show(null)
        assertEquals(0, manager.activeNotifications.size)
    }

    @Test
    fun withoutPermissionItSaysSo() {
        shadowOf(app).denyPermissions(Manifest.permission.POST_NOTIFICATIONS)
        assertFalse(show(update(chat("a", ProgressState.Working))))
        assertNull(running)
    }
}
