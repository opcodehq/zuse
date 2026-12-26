# Build with the monitor directory as context and a prepared Zuse guest as GUEST_IMAGE.
ARG GUEST_IMAGE=standalone
FROM debian:bookworm-slim AS standalone
RUN groupadd --gid 10001 zuse && useradd --uid 10001 --gid 10001 -m zuse
ENV HOME=/home/zuse
WORKDIR /home/zuse
CMD ["zuse-monitor", "serve"]

FROM rust:1.99-bookworm AS streamer
RUN apt-get update && apt-get install -y --no-install-recommends libxext-dev libxdamage-dev liblz4-dev libdeflate-dev libx264-dev libyuv-dev
WORKDIR /src
COPY stream/capture.c stream/raster.c stream/raster.h stream/video.c stream/video.h stream/scroll_delta.rs stream/palette.rs stream/framebuffer.rs ./
RUN rustc --edition=2021 -O --crate-type staticlib scroll_delta.rs -o libdelta.a
RUN cc -O3 -Wall -Werror capture.c raster.c video.c libdelta.a -o /usr/local/bin/zuse-capture -lX11 -lXext -lXdamage -lXfixes -lyuv -lx264 -llz4 -ldeflate -lm
COPY stream/Cargo.toml stream/Cargo.lock ./
COPY stream/src ./src
RUN cargo build --release --locked

FROM ${GUEST_IMAGE} AS guest
ARG BROWSER_PACKAGES="chromium chromium-sandbox"
USER root
RUN apt-get update && apt-get install -y --no-install-recommends \
    python3-aiohttp python3-xlib ${BROWSER_PACKAGES} openbox xvfb xauth xdotool ffmpeg python3-gi gir1.2-gtk-3.0 thunar mousepad xterm dbus-daemon x11-xserver-utils fonts-inter fonts-dejavu-core papirus-icon-theme librsvg2-common picom libxdamage1 liblz4-1 libdeflate0 libyuv0 libx264-164 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=streamer /usr/local/bin/zuse-capture /usr/local/bin/
COPY --from=streamer /src/target/release/zuse-display /usr/local/bin/zuse-display
COPY demo/control.py demo/control.js /usr/local/lib/poof/
COPY guest/desktop_style.py /usr/local/lib/poof/desktop_style.py
COPY guest/desktop /usr/local/lib/poof/desktop
COPY guest/assets/wallpaper.jpg /usr/local/share/zuse-monitor/wallpaper.jpg
COPY guest/zuse-monitor guest/zuse-apps /usr/local/bin/
RUN chmod 0755 /usr/local/bin/zuse-monitor /usr/local/bin/zuse-apps
ENV DISPLAY=:91 XAUTHORITY=/home/zuse/.local/state/zuse-monitor/Xauthority
USER 10001:10001

FROM guest AS screen-sharing
USER root
RUN apt-get update && apt-get install -y --no-install-recommends x11vnc && rm -rf /var/lib/apt/lists/*
USER 10001:10001
COPY --chmod=755 demo/screen-sharing /usr/local/bin/
CMD ["screen-sharing"]

FROM guest AS runtime
