# poof

The agent controls one X11 desktop. Its default size is 1920×1080. Set `-e POOF_DISPLAY_SIZE=2560x1600` on the container for a larger monitor. The Poof menu and dock launch Browser, Files and Terminal. Viewers can disconnect and return to the same running applications. The Rust streamer sends changed regions as lossless patches and uses indexed images or H.264 when a viewer needs a full frame. The guest user owns the applications and their files. The guest CLI works from the existing agent shell.

On a two-vCPU Boxd guest at 1080p, Chromium presented 60.1 distinct FPS over a 5 Mbps link with 60 ms RTT. Patched voxl presented 47.5 on the same test. During a two-job build the readings were 58.7 and 46.1 FPS. These are ten-second browser samples. [Full comparison and raw results](bench/native/RESULTS.md)

## Try Poof from a Mac over SSH

On the Linux host, run these commands from this directory. The container has its own desktop and no host directories mounted. Docker publishes the interactive controller on Linux loopback only. This demo uses Firefox ESR inside the guest because Docker can block Chromium’s sandbox startup. Use Chrome on the Mac for the Poof viewer.

```sh
docker compose -f compose.interactive.yaml up -d --build --wait
```

In Mac Terminal, replace `user@linux-host` with your SSH destination. The remote account needs Docker access. Keep the command running while using Chrome. It forwards the controller, reads a temporary credential over SSH and opens the viewer. Press Control-C to disconnect. Keep the viewer URL private.

```sh
ssh -T -o ExitOnForwardFailure=yes -L 127.0.0.1:16912:127.0.0.1:16912 user@linux-host \
  'docker exec -i poof-interactive-desktop-1 zuse-monitor attach-control' |
  (IFS= read -r key && open -a "Google Chrome" "http://127.0.0.1:16912/#$key" && cat >/dev/null)
```

Click inside the desktop to focus it. Type in Terminal, scroll a long page in Browser, drag windows and reload the tab to check reconnect. Only one tab can control the desktop at a time. To discard the desktop and its files, run `docker compose -f compose.interactive.yaml down` on Linux.

To check reconnects locally, run `node checks/drag.mjs poof-mac-test` on Linux with Playwright and Chromium configured as below. This starts a disposable container, checks for cursor trails, then measures cursor movement, terminal dragging and dragging with a 130 ms read delay once per second. Each sample runs for eight seconds. The test also checks window clipping after resize, maximize and restore. The Linux cgroup v2 counters measure guest CPU as a percentage of one core. Network throughput includes all traffic sent over the container’s eth0. Draw counts and gaps measure canvas callbacks in Chromium. The host browser and SSH are outside the guest measurements.

## Click around from a Mac with VNC

With Docker Desktop running, execute these commands from the checkout.

```sh
docker compose up -d --build --wait
docker compose exec -T desktop cat /home/zuse/.local/state/zuse-monitor/vnc-password
open vnc://127.0.0.1:5905
```

Enter the printed password in Screen Sharing. Click a dock icon or type in Mousepad. Screen Sharing uses VNC for this interactive demo and shares poof’s X11 display with the agent. The port is bound to the Mac’s loopback address. Run `docker compose stop` when finished.

## Run on one Linux machine

Build the standalone image. Host networking makes the guest's loopback listener reachable on the Linux host. Use a machine where port 6901 is free.

```sh
docker build -t zuse-monitor-mvp .
docker run -d --name monitor --network host --shm-size=256m zuse-monitor-mvp
docker exec monitor zuse-monitor password
```

Open `http://127.0.0.1:6901/` and enter the viewer password shown in your terminal. A remote viewer can use an authenticated SSH local forward. The server refuses viewer input, clipboard and file transfer. Keep the password private.

```sh
docker exec -d monitor zuse-monitor launch chromium --app=about:blank
docker exec monitor zuse-monitor screenshot /tmp/before.png
docker cp monitor:/tmp/before.png ./before.png
docker exec monitor zuse-monitor click 400 300
docker exec monitor zuse-monitor type 'Hello from the agent'
docker exec monitor zuse-monitor key Return
docker exec monitor zuse-monitor scroll down
```

Chromium requires a working browser sandbox. If the container runtime blocks its sandbox, use a guest VM or an X11 application installed in the image for the smoke test. The automated Playwright fixture uses an isolated local page.

## Open from Zuse desktop

Turn on **Desktop** in **Settings → Cloud computer**, open a chat, and select **Desktop** from the right sidebar’s **+** menu. A cloud chat uses its own computer. A local chat lets you select an existing cloud computer. The sidebar’s expand button gives Desktop the conversation area.

Zuse prepares SSH with the computer’s pinned host key and runs `zuse-monitor attach-control`. The interactive viewer uses guest loopback port 6912 and a separate credential sent through the SSH session. Port 6901 remains available for read-only clients. Closing the tab disconnects the viewer. Applications continue running on the machine until the machine stops. `zuse-monitor stop` stops the display and its applications. A computer whose image has no `zuse-monitor` shows “Desktop isn’t on this computer yet”. Managed bases include it when built with a monitor archive; see [Cloud Desktop](../MANAGED_BASE_RELEASES.md#cloud-desktop).

## Test an app and film it

`zuse-computer` is for the agent on the machine. It takes pictures, sends clicks and keys, and films the desktop with chapters and pass or fail marks.

```sh
zuse-computer open http://localhost:3000
zuse-computer record "Sign up with a new account"
zuse-computer step "Fill in the form"
zuse-computer do '[{"kind":"click","x":640,"y":131},{"kind":"text","text":"Ada"}]'
zuse-computer check pass --title "Check the page greets Ada by name"
zuse-computer stop
zuse-computer post https://github.com/OWNER/REPO/pull/NUMBER
```

`do` compares the screen with the last picture first and sends nothing if it changed. `post` draws the title, a chapter bar and the chapter list around the film, because a comment cannot show the player page. It attaches the video as a player on public repositories. GitHub lets anyone with the address open an attached file, so on private ones the video goes into the repository under `refs/zuse/videos/` and the comment shows a moving preview that links to it. Agents get these steps as the `test-video` skill.

## Desktop appearance

The desktop uses a sunset mountain wallpaper, a compact top bar and a three-icon dock. Click Poof for application shortcuts or the button next to the clock to show and restore the desktop. The left-side window controls close, minimize and maximize windows. The dock marks running applications: click to focus an existing window, or Shift-click to open another. Files opens the workspace directory when it exists, with Documents as the fallback. Maximized windows leave room for both bars.

The desktop clips rounded corners with X Shape when windows open or resize. Picom uses XRender for translucent title bars and shadows. Blur is limited to the dock and top bar. Set `POOF_COMPOSITOR=0` to run without it. Files opens in icon view with a location field and sidebar shortcuts. Ctrl+M toggles the Files menu bar. Mousepad uses the same graphite theme and opens from Files.

GTK, editor, file-manager and window-manager defaults are installed when the desktop starts. Existing explicit settings and window-manager configuration are preserved. The terminal uses the shared palette through X resources. The dock uses X11 shape clipping and event driven running indicators; the clock updates once a minute.

New images include the UI font, icon theme and session bus. The monitor archive includes all theme assets.

## Streaming implementation

The Rust service shares a capture worker among viewers of each protocol version and stops it when the last viewer disconnects. XDamage wakes the worker after a paint. The capture adapter alternates between two MIT-SHM images. The Rust encoder locates the changed rectangle, estimates its vertical movement, and sends replacement pixels for the parts that differ. Patches use LZ4, with DEFLATE available for larger updates. Desktops with up to 256 colors can use a lossless indexed recovery image. Repeated scanlines share one row in its dictionary. Richer images fall back to libyuv and x264. After a video fallback, the regional stream keeps video active for at least 500 ms after the last unpatchable update.

Video work follows the damage. The encoder converts and analyses only the macroblocks that changed, and picks each picture’s quantizer from the damaged area and the bytes recent pictures needed, for a 4 Mbit/s target. When even the coarsest pictures exceed that target, capture slows down to keep stale frames off the link. Viewers keep their decoder across patches, so returning to video continues from the previous picture. A keyframe is sent only after a viewer joins or falls behind. Once the desktop pauses for 150 ms, the worker sharpens the last picture until its compression loss is no longer visible, or replaces it with a lossless image when the desktop has at most 256 colors.

A viewer requests a recovery frame when it connects or falls behind. An idle desktop sends a heartbeat every five seconds. The legacy routes keep periodic keyframes for existing readers. The WebCodecs viewer applies each patch in order on the same canvas. During continuous motion it allows up to 7 ms for arrival jitter. The first frame after idle is drawn immediately. FFmpeg handles on-demand PNG screenshots. HTTPS viewers use authenticated binary WebSockets so a proxy can forward each frame immediately. The embedded loopback viewer uses an authenticated HTTP stream through the SSH forward. Screenshots require the same guest credential.

The poof image builds from this directory. The only use of voxl in this experiment is as a separately installed benchmark competitor and a source of common measurement fixtures. The native H.264 fallback uses x264. Its licensing still applies to distribution.

## Reproduce the checks

From this directory, run the capture tests locally without a display. The second command times the Rust patch encoder alone for narrow and full-width scrolls. Compare medians on the same machine with the same compiler and load.

```sh
cargo test --locked --manifest-path stream/Cargo.toml --test capture
rustc --edition=2021 -O --test stream/scroll_delta.rs -o /tmp/poof-tests
/tmp/poof-tests --ignored --nocapture time_regional_patches
```

Run the browser checks in an isolated 1080p guest with the monitor running. Use Node 22+, Playwright, Chromium, a C compiler and X11/Xext headers. The benchmark needs a spare loopback port 7902. Input automation operates the guest desktop.

```sh
npm install --prefix /tmp/monitor-tools playwright@1.65.1
export PLAYWRIGHT_NODE_MODULES=/tmp/monitor-tools/node_modules/
export CHROMIUM=/usr/bin/chromium
export DISPLAY=:91 XAUTHORITY="$HOME/.local/state/zuse-monitor/Xauthority"
zuse-monitor start
node ./checks/smoke.mjs /tmp/agent.png /tmp/viewer.png
bash ./bench/bench.sh
```

To check mixed desktop motion, build `zuse-capture` as in the Dockerfile and run `python3 checks/mixed-motion.py /path/to/zuse-capture`. This uses a separate 1080p Xvfb display and checks sustained capture, keyframe frequency and payload bandwidth. It fails on a stream that alternates patches and full video recovery images at roughly 30 switches per second.

For browser presentation, compile `checks/mixed-motion.c` with `cc -O2 checks/mixed-motion.c -o /tmp/mixed-motion -lX11`, run it on an isolated monitor display, then run `node bench/mixed-bench.mjs`. The benchmark samples distinct pixel frame IDs over ten seconds and reports the slowest second as well as the average. Set `MONITOR_BROWSER=webkit` to test WebKit, `MONITOR_VIEWER_PORT` for the interactive proxy or a shaped link, and `MONITOR_VIEWER_TOKEN` for its separate controller credential. Set `MONITOR_SAMPLE_MODE=timing` to diagnose video presentation without reading pixels each display tick. This mode reports video draw rate, display callback rate and mean video draw time; its distinct count uses drawn video timestamps rather than pixel markers. Synthetic capture checks do not certify the physical embedded viewer or the live SSH path. A local headless WebKit sample through the interactive proxy at 5 Mbps / 60 ms improved from 18.4 distinct FPS (14.9 in the slowest second) to 41.2 (37.8). These are single ten-second runs with source, server and viewer on the same machine. [Raw mixed-motion samples](bench/mixed-motion-results.json)

The smoke test compares guest input with the read-only viewer, exercises viewer reconnect, and captures both views. Set `MONITOR_VIEWER_PORT` to exercise a local SSH forward. On Linux, pipe `zuse-monitor password` to `python3 ./checks/webkit-probe.py /path/to/zuse-webkit <forwarded-port>` from a separate desktop display to test the real Zuse WebKit helper.

The benchmark builds its own X11 scrolling document. The viewer samples its binary frame counter at animation-frame boundaries and counts distinct IDs in ten seconds. A local TCP proxy applies a 30 Mbit/s limit and 30 or 60 ms RTT. A separate browser workload measures input-to-visible latency by checking a known color transition. CPU is capture worker process time divided by wall time. Run in an otherwise isolated guest with one capture worker.

## Matched comparison

See the [Boxd native and browser comparison](bench/native/RESULTS.md) for 2560×1600 desktop measurements. See [the head-to-head benchmark](bench/BENCHMARK.md) for the common workload, repeated runs, build contention and reproduction instructions. The following sections document earlier prototypes.

## Native capture results

With capture, the scrolling application and Chromium viewer sharing the same two logical CPUs, the previous Zuse FFmpeg-based path delivered 24.9 distinct FPS at 1080p and 30 ms RTT. The new scrolling path delivered 52.9 on the same test. At 60 ms RTT it delivered 58.7. Each run sampled ten seconds. A separate CSS animation produced 18.3 and 19.3 viewer updates/s at 30 and 60 ms RTT respectively. In the input test at 30 ms RTT, first frame was 283 ms and p95 typing-to-visible latency was 122 ms. These figures measure the desktop the viewer actually drew. The historical comparison below used a different scrolling pattern.

## Historical voxl baseline on the current VM

One run per condition, Debian guest image, stock x264, CPU encoding, 1920×1080. Guest display, encoder, test generator and Chromium viewer shared two logical CPUs by affinity. The contended run added a cold two-job Rust build pinned to the same CPUs. The link shaper capped throughput at 30 Mbit/s. The input timing starts before the agent CLI runs. Stalls, CPU and bandwidth come from the separate five-second CSS animation workload. CPU covers the streamer only.

| Build load | RTT | Distinct scrolling FPS | First frame (ms) | Type / wheel p95 (ms) | Animation gaps >50 ms / worst (ms) | Encoder cores | Animation kbit/s |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 30ms | 34.3 | 546 | 189 / 366 | 49 / 150 | 0.2 | 424 |
| Idle | 60ms | 29.3 | 769 | 256 / 411 | 45 / 133 | 0.2 | 377 |
| Cargo build | 30ms | 30.2 | 716 | 312 / 430 | 41 / 167 | 0.14 | 349 |
| Cargo build | 60ms | 25.6 | 659 | 231 / 407 | 44 / 150 | 0.17 | 375 |

On the unrestricted eight-CPU VM, scrolling averaged 51.3 and 50.4 distinct FPS at 30 and 60 ms RTT. Under a four-job build those averages fell to 44.3 and 41.4. The 60 FPS target remains open. Profile capture, guest rendering and client presentation on separate machines before choosing a replacement encoder. The experiment did not test 120 Hz.

The standalone image measured 936 MB uncompressed with Chromium installed. A separate smoke test exercised an authenticated SSH forward, verified a 401 for anonymous screenshot access, typed a unique value, reopened the Chrome viewer and observed it again. The compiled Linux Zuse WebKitGTK helper also negotiated H.264 through the forward. Zuse staging and a physical Mac display were outside the local performance measurements.

## Independent streamer results

Before the native capture worker, the poof server used FFmpeg/libx264 for video. These numbers describe that earlier implementation.

| Implementation | 1080p distinct scrolling FPS at 30 ms RTT |
|---|---:|
| Original voxl baseline | 34.3 |
| poof server with experimental VP8 encoding | 3.1 |
| poof server with low-latency H.264 encoding | 19.7 |

These are single exploratory measurements with two CPUs shared by the guest and viewer. The H.264 experiment also reached 19.5 distinct scrolling FPS at 60 ms RTT. Encoder settings and delivered image quality differ. The final build also discards duplicate capture timestamps. Those exploratory runs preceded the matched experiment above.

The standalone image passed a separate read-only viewer, guest input, screenshot and reconnect smoke test. On the live VM, the agent opened the file manager from the launcher, used the editor to save a file, and verified that file on the machine. A fresh external Chromium viewer authenticated over a temporary HTTPS tunnel and decoded the shared desktop. Requests to the external video endpoint without a viewer credential returned 401.
