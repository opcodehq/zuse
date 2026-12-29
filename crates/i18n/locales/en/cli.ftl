# CLI presentation only. Commands, flags, URLs, credentials and MCP output retain their wire spelling.

cli-about = Serve the Zuse browser client and local agent engine

cli-usage = Usage

cli-options = Options

cli-commands = Commands

cli-help = Print help

cli-language = Interface language, or system

cli-listen = Browser server listening address

cli-ipc_port = Loopback RPC port for agent tools; 0 selects an available port

cli-data_dir = Local data directory

cli-assets = Browser client assets directory

cli-token = Browser authentication token

cli-public_origin = Public HTTPS origin

cli-tls_cert = PEM certificate chain for direct HTTPS

cli-tls_key = Matching PEM private key

cli-relay_origin = Public relay origin

cli-relay_host_token_file = Relay routing credential file

cli-mcp = Serve agent tools over stdio, forwarding to the local engine

cli-invalid_arguments = Invalid arguments. Check the usage below.

cli-unknown_argument = Unknown option or command. Check the usage below.

cli-missing_argument = A required argument is missing. Check the usage below.

cli-relay_requires_credentials = Relay access requires its origin and host token file

cli-https_requires_keys = Direct HTTPS requires both --tls-cert and --tls-key

cli-https_required = Non-loopback listening requires --tls-cert/--tls-key or --public-origin for an HTTPS reverse proxy

cli-create_data_failed = Could not create the local data directory

cli-resolve_data_failed = Could not resolve the local data directory

cli-bind_failed = Could not bind the agent RPC port; choose another --ipc-port

cli-missing_home = HOME or --data-dir is required

# $port is a port number, never locale-formatted.
cli-listening = Agent tools listen on 127.0.0.1:{ $port }

# $url is an access link. Preserve the complete URL verbatim.
cli-open = Open { $url }

cli-account = Sign in and link this computer when the server starts

cli-pair = Create a private link for another device

cli-pair_label = Name shown in Connected devices

cli-pair_app = Show the QR code for the Zuse app instead of a browser
cli-pair_json = Print the links as JSON, for scripts and the Zuse apps
cli-pair_tailscale = Turn on Tailscale and Tailscale HTTPS first, so the link works from anywhere on your tailnet

cli-login = Sign in to your Zuse account

cli-logout = Sign out of your Zuse account

cli-link = Make this computer available through your Zuse account

cli-link_name = Computer name shown in your account

cli-unlink = Stop making this computer available through your account

cli-status = Show account and network status

cli-server_unavailable = No Zuse server is running on agent port { $port }. Start zuse serve first, or pass --ipc-port.

cli-default_device = New device

cli-browser_link = Browser: { $url }

cli-app_link = Zuse app: { $url }

cli-certificate_warning = Your browser will warn about this computer's private certificate the first time. Continue only on a network you trust.

cli-link_warning = Anyone with this link can use this computer. Unused links expire in ten minutes.

cli-local_only = This link only works on this computer. Start zuse serve with --lan or --account to connect other devices.

cli-sign_in_prompt = Open { $url } and confirm the code { $code }

cli-signed_in = Signed in as { $email }

cli-signed_out = Signed out

cli-sign_in_failed = Sign-in did not finish

cli-linked = Available through your account as { $name } at { $url }

cli-unlinked = This computer is no longer available through your account

cli-status_signed_in = Account: { $email }

cli-status_signed_out = Account: not signed in

cli-status_linked = Computer: { $name } at { $url }

cli-status_unlinked = Computer: not linked to an account

cli-status_no_routes = Network: this computer only

cli-assets_missing = Browser files were not found. Browsers cannot open this server until you pass --assets or set ZUSE_WEB_ASSETS.

cli-invitation_failed = Could not create a connection link

cli-zuse_about = Multi-device controller for coding agents

cli-arguments = Arguments

cli-version = Print version

cli-engine_port = Loopback RPC port of the engine, by default ZUSE_IPC_PORT or 27654; with serve, 0 selects an available port

cli-lan = Let paired devices on this network and tailnet connect directly, end-to-end encrypted

cli-lan_port = Port for --lan connections

cli-tailscale_serve = Also publish --lan over Tailscale HTTPS for browsers

cli-headless = Run the engine without a window

cli-overview_status = Show workspace, engine and remote access status

cli-session_login = Sign in and turn on workspace sync for the next engine start

cli-login_no_browser = Print a sign-in link instead of opening a browser on this computer

cli-session_logout = Remove the saved session; the next engine start is local only

cli-sync = Show live sync state from the running engine

cli-daemon = Run Zuse as a background service

cli-daemon_install = Install, enable and start the service

cli-daemon_serve = Run zuse serve with the arguments that follow, instead of zuse headless

cli-daemon_serve_args = Arguments for zuse serve

cli-daemon_uninstall = Stop and remove the service

cli-daemon_start = Start the installed service

cli-daemon_stop = Stop the service

cli-daemon_restart = Restart the service

cli-daemon_status = Show the service status

cli-daemon_logs = Show the end of the service log

cli-update = Check for a newer release and install it

cli-update_check = Only report whether an update is available

cli-appshot = Take an Appshot in the running app
cli-open_app = Open the desktop app
cli-zuse_link_expected = Expected a Zuse link (zuse://…)

cli-open_url = Zuse link to open

cli-paired_link_file = Private file holding a pairing link to connect with

cli-desktop_missing = The Zuse desktop app is not installed here, so there is no window to open. Use one of these commands instead.

cli-status_remote = Remote access

# zuse usage. The names from "Agent" on are column headings.
cli-usage_about = Show tokens, cost and plan limits of this computer
cli-usage_since = First day to count, as YYYY-MM-DD. Without it, the week that ends with the last day
cli-usage_until = Last day to count, as YYYY-MM-DD. Without it, today
cli-usage_json = Print JSON, for scripts
cli-usage_backwards = --since must not be after --until.
cli-usage_no_engine = Zuse isn't running on this computer: nothing answers on port { $port }. Open Zuse or start zuse serve, then try again. If its engine uses another port, pass --ipc-port.
cli-usage_heading = Usage on this computer from { $since } to { $until }
cli-usage_empty = No usage was recorded on this computer from { $since } to { $until }.
cli-usage_agent = Agent
cli-usage_model = Model
cli-usage_tokens = Tokens
cli-usage_input = Input
cli-usage_output = Output
cli-usage_cached = Cached
cli-usage_cost = Cost
cli-usage_total = Total
cli-usage_estimated = Costs are estimated.
cli-usage_unpriced = Costs are estimated. Some models are unpriced, so the real cost is higher.
cli-usage_limits = Plan limits
cli-usage_window = Limit
cli-usage_left = Left
cli-usage_resets = Resets
cli-usage_checked = Checked
cli-usage_no_limits = No plan limits are known. Open Usage in Zuse to read them from your agents.

cli-doctor = Check this installation and say how to fix what is wrong

cli-doctor_json = Print the report as JSON, for scripts
