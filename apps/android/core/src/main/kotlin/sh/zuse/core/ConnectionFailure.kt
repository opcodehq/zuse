package sh.zuse.core

/** Why a connection failed, as far as deciding whether to keep retrying goes. */
object ConnectionFailure {
    /** Codes hosts and the cloud give for failures retrying won't fix until the user acts. */
    private val userActionCodes =
        setOf(
            "authentication-required",
            "access-unavailable",
            "protocol-incompatible",
            "identity-changed",
            "ConnectAuthError",
            "cloud_workspace_unavailable",
            "workspace_runtime_update_required",
            "cloud_image_rebuild_required",
            "cloud_auth_setup_required",
            "workspace-paused",
        )

    /** The code a failure carries: an HTTP error code or an RPC error tag. */
    fun code(failure: Throwable): String? =
        when (failure) {
            is HttpRequestFailure -> failure.code
            is RpcRequestFailure -> failure.tag
            else -> null
        }

    /**
     * Whether trying again won't help until the user does something, like signing in again or
     * pairing again with a computer that changed its identity or certificate.
     */
    fun needsUser(failure: Throwable): Boolean =
        code(failure) in userActionCodes || failure.message?.contains("Pair again") == true
}
