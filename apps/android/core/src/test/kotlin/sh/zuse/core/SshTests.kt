package sh.zuse.core

import java.net.ServerSocket
import java.nio.file.Files
import kotlin.test.*
import kotlinx.coroutines.runBlocking
import org.apache.sshd.common.config.keys.PublicKeyEntry
import org.apache.sshd.server.SshServer
import org.apache.sshd.server.auth.pubkey.PublickeyAuthenticator
import org.apache.sshd.server.forward.AcceptAllForwardingFilter
import org.apache.sshd.server.keyprovider.SimpleGeneratorHostKeyProvider

class InvitationTests {
    private val fragment = "#pair=eyJ2IjoxLCJpZCI6ImFiYyJ9AAAAAAAA"

    @Test
    fun rejectsLinksWithCredentialsOrOtherSchemes() {
        assertNull(Invitation.parse("http://user:pw@10.0.0.2/$fragment"))
        assertNull(Invitation.parse("ftp://10.0.0.2/$fragment"))
        assertNull(Invitation.parse("http://10.0.0.2/#token=abc"))
    }
}

class SshTests {
    private val identity = SshIdentity.generate("zuse-test")
    private lateinit var server: SshServer

    @BeforeTest
    fun start() {
        val publicKey = PublicKeyEntry.parsePublicKeyEntry(identity.publicKey).resolvePublicKey(null, null, null)
        server =
            SshServer.setUpDefaultServer().apply {
                host = "127.0.0.1"
                port = 0
                keyPairProvider =
                    SimpleGeneratorHostKeyProvider(Files.createTempFile("host", ".key").also { Files.delete(it) })
                publickeyAuthenticator = PublickeyAuthenticator { _, key, _ -> key == publicKey }
                passwordAuthenticator =
                    org.apache.sshd.server.auth.password.PasswordAuthenticator { user, password, _ ->
                        user == "ana" && password == "secret"
                    }
                // Like sshd, run each command through a shell.
                commandFactory =
                    org.apache.sshd.server.command.CommandFactory { channel, command ->
                        org.apache.sshd.server.shell.ProcessShellFactory(command, "/bin/sh", "-c", command)
                            .createShell(channel)
                    }
                forwardingFilter = AcceptAllForwardingFilter.INSTANCE
                start()
            }
    }

    @AfterTest fun stop() = server.stop(true)

    private fun target(hostKey: String? = null, password: Boolean = false) =
        SshTarget("127.0.0.1", "ana", server.port, hostKey, password)

    @Test
    fun signsInWithAPasswordAndRefusesAChangedHostKey() = runBlocking {
        val first = SshSession.open(target(password = true), null, "secret").use { it.hostKey }
        SshSession.open(target(first), identity, null).use { assertEquals(first, it.hostKey) }
        val changed =
            assertFailsWith<SshException> {
                SshSession.open(target("SHA256:somethingelse"), identity, null)
            }
        assertEquals(SshException.Kind.HostKeyChanged, changed.kind)
        val refused = assertFailsWith<SshException> { SshSession.open(target(password = true), null, "nope") }
        assertEquals(SshException.Kind.Auth, refused.kind)
    }
}
