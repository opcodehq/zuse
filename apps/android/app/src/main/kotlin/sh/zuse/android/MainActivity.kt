package sh.zuse.android

import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels

class MainActivity : ComponentActivity() {
    private val workspace: WorkspaceViewModel by viewModels()
    private val connectivity by lazy { getSystemService(ConnectivityManager::class.java) }
    /** The phone's network changing is the signal to look for a better route to each computer. */
    private val networkCallback =
        object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                sh.zuse.core.PairedNetwork.changed()
                runOnUiThread {
                    refreshNetwork()
                    workspace.networkRecovered()
                }
            }

            override fun onCapabilitiesChanged(
                network: Network,
                capabilities: android.net.NetworkCapabilities,
            ) {
                runOnUiThread(::refreshNetwork)
            }

            override fun onLost(network: Network) {
                sh.zuse.core.PairedNetwork.changed()
                runOnUiThread {
                    refreshNetwork()
                    // Retries pause without a network; another default network may follow.
                    workspace.networkChanged((application as ZuseApplication).network.online)
                }
            }
        }

    private fun refreshNetwork() =
        (application as ZuseApplication).network.refresh(connectivity)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // Once: the system hands the same link back each time it recreates the activity.
        if (savedInstanceState == null) intent.data?.let(workspace::handleLink)
        connectivity.registerDefaultNetworkCallback(networkCallback)
        setContent {
            ZuseTheme {
                ZuseApp(workspace, openUri = { startActivity(Intent(Intent.ACTION_VIEW, it)) })
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        intent.data?.let(workspace::handleLink)
    }

    override fun onStart() {
        super.onStart()
        refreshNetwork()
        workspace.setForeground(true)
    }

    override fun onStop() {
        workspace.setForeground(false)
        super.onStop()
    }

    override fun onDestroy() {
        connectivity.unregisterNetworkCallback(networkCallback)
        super.onDestroy()
    }
}
