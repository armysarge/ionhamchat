FROM rust:1.100.0-trixie

RUN apt-get update && apt-get install -y --no-install-recommends \
        dbus-daemon libpulse-dev pipewire pipewire-pulse pulseaudio-utils python3 python3-numpy wireplumber \
    && rm -rf /var/lib/apt/lists/*

RUN git clone --quiet --no-checkout https://github.com/NR5P/xara.git /src/xara \
    && git -C /src/xara checkout --quiet --detach d4c1ef74196a3e563f07faf44bceb762f8032ea2 \
    && cargo build --manifest-path /src/xara/Cargo.toml --locked --release \
        --no-default-features --features pulse -p xara --bin xara \
    && install /src/xara/target/release/xara /usr/local/bin/xara

RUN git clone --quiet --no-checkout https://github.com/jesseforkum/ion-hf.git /src/ion-hf \
    && git -C /src/ion-hf checkout --quiet --detach 1eb7dca01803e120eeb0924fd02d4ccc563557a4 \
    && cd /src/ion-hf/crates/ion-dsp \
    && sed -e 's/const RATE: u32 = 8_000;/const RATE: u32 = 48_000;/' \
           -e 's/const DELAY: usize = 320;/const DELAY: usize = 1920;/' \
           -e 's/const OUT_GAIN: f32 = 0.5;/const OUT_GAIN: f32 = 0.25;/' \
           examples/ionos_pipe.rs >/tmp/ionos_pipe_48k.rs \
    && rustc --edition=2024 --crate-type lib --crate-name ion_dsp -O src/lib.rs -o /tmp/libion_dsp.rlib \
    && rustc --edition=2024 -O /tmp/ionos_pipe_48k.rs --extern ion_dsp=/tmp/libion_dsp.rlib \
        -o /usr/local/bin/ionos-pipe

COPY xara/run-pipewire.sh xara/xara-pulse-bridge.py /lab/xara/
COPY data2g/hf_channel.py /lab/data2g/
ENTRYPOINT ["dbus-run-session", "--", "bash", "/lab/xara/run-pipewire.sh", "/usr/local/bin/xara", "/usr/local/bin/ionos-pipe"]
