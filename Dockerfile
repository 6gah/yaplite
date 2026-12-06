# yaplite in a container: one binary, the config from the environment, the
# secret in /data. Build from this folder:
#
#   docker build -t yaplite .
#   printf '%s' 'YOUR_TOKEN' > token && chmod 600 token
#   docker run -d --name yaplite -p 127.0.0.1:8095:8095 \
#     -v yaplite-data:/data -v "$PWD/token:/run/secrets/discord-token:ro" \
#     -e YAPLITE_TOKEN_FILE=/run/secrets/discord-token \
#     -e YAPLITE_PUBLIC_URL=https://text.example.com yaplite
#   docker exec yaplite yaplite login-url
#
# With no token at all, the container serves the first-run page instead: read
# the address from `docker logs yaplite`, open it, and scan the QR code with
# your phone; the login is saved in the volume.
#
# The token file must be mode 600 and readable by uid 10001 inside the
# container (chown 10001 token, or use Docker/Podman secrets).

FROM docker.io/library/rust:1-bookworm AS build
# libwebrtc's glue needs a recent clang (Debian bookworm's 14 is too old), from apt.llvm.org.
ARG LLVM=19
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake pkg-config unzip curl git ca-certificates gnupg lsb-release wget software-properties-common \
 && curl -fsSL https://apt.llvm.org/llvm.sh -o /tmp/llvm.sh && bash /tmp/llvm.sh $LLVM \
 && apt-get install -y --no-install-recommends libclang-$LLVM-dev \
 && rm -rf /var/lib/apt/lists/* /tmp/llvm.sh
# LiveKit's prebuilt libwebrtc, the same archive Yapfast's Nix shell pins.
ARG WEBRTC_URL=https://github.com/livekit/rust-sdks/releases/download/webrtc-51ef663/webrtc-linux-x64-release.zip
RUN curl -fsSL "$WEBRTC_URL" -o /tmp/webrtc.zip && unzip -q /tmp/webrtc.zip -d /opt/webrtc && rm /tmp/webrtc.zip
ENV LK_CUSTOM_WEBRTC=/opt/webrtc/linux-x64-release CC=clang-19 CXX=clang++-19 LIBCLANG_PATH=/usr/lib/llvm-19/lib
WORKDIR /src/yaplite
COPY . .
RUN cargo build --release --locked && cp target/release/yaplite /usr/local/bin/yaplite

FROM docker.io/library/debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libstdc++6 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /data --create-home yaplite
COPY --from=build /usr/local/bin/yaplite /usr/local/bin/yaplite
USER yaplite
ENV YAPLITE_LISTEN=0.0.0.0:8095 YAPLITE_DATA_DIR=/data
VOLUME /data
EXPOSE 8095
ENTRYPOINT ["yaplite"]
