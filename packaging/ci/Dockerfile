# Pinned Rust on Debian 12 keeps the release ABI at glibc 2.36.
FROM rust:1.100-bookworm@sha256:ade39a710ef85f3506cffcfec3e8a24ba090badef1dff2fb798f71d878833fea
RUN sed -i "s/^Types: deb$/Types: deb deb-src/" /etc/apt/sources.list.d/debian.sources \
    && apt-get update && apt-get install -y --no-install-recommends \
    build-essential autoconf automake libtool meson ninja-build patch pkg-config git ca-certificates python3 python3-xlib python3-tk \
    libpipewire-0.3-dev libusb-1.0-0-dev libclang-dev pipewire-bin libdrm-dev libxkbcommon-dev libxkbcommon-x11-0 libegl1 libwayland-dev libxcb-render0-dev \
    libxcb-shape0-dev libxcb-xfixes0-dev libssl-dev \
    ffmpeg adb binutils patchelf squashfs-tools file \
    nasm libx264-dev libx265-dev libvpx-dev libaom-dev libva-dev zlib1g-dev \
    xvfb xauth x11-utils xinput dbus-x11 at-spi2-core libglib2.0-bin libgl1-mesa-dri
# Source indexes are required for exact corresponding-source downloads.

# T2882: packaging runs `bash -lc`; /etc/profile resets PATH, so login shells
# must restore the image's Rust toolchain directory.
RUN printf '%s\n' 'case ":$PATH:" in *:/usr/local/cargo/bin:*) ;; *) PATH="/usr/local/cargo/bin:$PATH" ;; esac' \
        > /etc/profile.d/blent-rust.sh \
    && bash -lc 'command -v cargo'

# T2738: Debian 12 ships Python 3.11, which lacks tarfile.data_filter. The
# packaging entry point runs python3.12 in this Debian 12 ABI environment.
ARG BLENT_PACKAGE_PYTHON_VERSION=3.12.16
ARG BLENT_PACKAGE_PYTHON_SHA256=b5796915dc45ff745cfb4e990a7e7c93d6f546328a102ce31448d69ebc37575c
RUN apt-get install -y --no-install-recommends curl xz-utils libffi-dev libbz2-dev liblzma-dev \
        libsqlite3-dev libreadline-dev libncurses-dev uuid-dev \
    && curl -fsSLo /tmp/python.tar.xz \
        "https://www.python.org/ftp/python/${BLENT_PACKAGE_PYTHON_VERSION}/Python-${BLENT_PACKAGE_PYTHON_VERSION}.tar.xz" \
    && echo "${BLENT_PACKAGE_PYTHON_SHA256}  /tmp/python.tar.xz" | sha256sum -c - \
    && mkdir /tmp/python && tar -xJf /tmp/python.tar.xz -C /tmp/python --strip-components=1 \
    && cd /tmp/python && ./configure --prefix=/opt/python3.12 --without-ensurepip \
    && make -j"$(nproc)" && make altinstall \
    && ln -s /opt/python3.12/bin/python3.12 /usr/local/bin/python3.12 \
    && cd / && rm -rf /tmp/python /tmp/python.tar.xz \
    && python3.12 -c "from tarfile import data_filter"

RUN git clone --depth 1 --branch v1.15.0 https://github.com/DisplayLink/evdi /opt/evdi \
    && make -C /opt/evdi/library \
    && make -C /opt/evdi/library install PREFIX=/usr/local \
    && ldconfig
WORKDIR /work
