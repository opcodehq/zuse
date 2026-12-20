package sh.zuse.android

import android.app.Application

class ZuseApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        ru.noties.jlatexmath.JLatexMathAndroid.init(this)
        AIConsent.init(this)
        NewChatMemory.init(this)
        registerPullRequestPanes()
        registerInternPanes()
        sh.zuse.core.PairedNetwork.routesDirectory = filesDir.resolve("paired-routes").path
        TailnetController.init(this)
    }

    val uiParser by lazy { NativeUiParser(this) }
    val vault by lazy { Vault(this) }
    val account by lazy { Account(vault) }
    val tunnels by lazy { SshTunnels(vault) }
    val network = PhoneNetwork()
}
