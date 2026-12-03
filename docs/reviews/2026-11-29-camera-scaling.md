# Tablet camera scaling at 30 fps

T1829, RugKing Pad 2 Pro, Android 16. Both front and rear cameras advertised 640×360. Neither listed 320×180, 800×450 or 960×540 as a native output. Both admitted these three sizes through a SurfaceTexture and GLES linear filter into the hardware H.264 encoder, c2.unisoc.avc.encoder. The 2560×1440 and 3840×2160 output candidates failed the encoder size/rate check at 30 fps. A camera advertising a capture size alone is insufficient.

Each observation lasted ten seconds, with the existing Blent display active. Rates below use the first through last encoded output and exclude startup. CPU is whole trial-process CPU time in those ten seconds. Process PSS was sampled after the run, before closing handles. Thermal status stayed at zero in all 28 physical captures. Camera capture-result callbacks exceeded encoded outputs by one to three in normal runs, including pipeline startup/drain boundaries.

| Capture → encoded | Trials | Sustained fps | p95 output gap ms | p95 extra queue age ms | CPU seconds | End PSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 360p → 360p direct | 6 | 29.93–30.05 | 37.7–39.4 | 6.4–7.8 | 1.60–1.69 | 35–44 |
| 360p → 180p | 4 | 30.02–30.11 | 36.5–36.7 | 32.6–33.6 | 2.13–2.25 | 45–54 |
| 360p → 450p | 4 | 30.01–30.12 | 36.5–37.0 | 4.3–4.6 | 2.23–2.91 | 41–51 |
| 360p → 540p | 4 | 30.01–30.11 | 36.7–36.9 | 4.3–5.2 | 2.24–2.34 | 49–59 |
| 720p → 720p direct | 4 | 29.93–30.03 | 38.3–39.8 | 7.2–8.9 | 1.63–1.65 | 45–55 |
| 720p → 1080p | 2 | 30.01–30.12 | 34.8–37.1 | 2.7–6.0 | 2.12–2.38 | 48–62 |
| 1080p → 720p | 2 | 29.95–30.12 | 36.8–37.1 | 4.9–5.7 | 2.29–2.32 | 58–68 |
| 360p → 180p, forced 45 ms/render delay | 2 | 20.06 | 52.0 | 34.4–35.2 | 1.82–2.06 | 48–55 |

Both lenses report an unknown sensor clock domain. For each run, extra queue age subtracts the smallest observed host-on-tablet receipt minus encoder PTS from each such difference. This measures queue variation against the 150 ms budget. Absolute optical, network and virtual-camera latency remain unmeasured. Delay injection showed bounded latest-frame delivery with 98–101 fewer outputs than capture callbacks per run. CPU and PSS increase with GPU scaling under normal load.

Six synthetic moving-target trials exercised the actual tablet GL and encoder with four asymmetric gray quadrants and one moving vertical stripe. FFmpeg verified all 180 of 180 decoded frames, including both axes, stripe position, size, and order. Physical camera measurements used the surroundings as found. The moving target was generated at the camera-input surface. T1830 owns product integration. Prefer direct output when the lens and hardware encoder both advertise it.

The raw scalar observations cover 28 physical captures, 12 rejected profiles and six synthetic trials. No camera pictures were retained. The separate measurement package was removed after its service retired. [Raw measurements](artifacts/2026-11-29-camera-scale/observations.json.gz)

To reproduce, use the scripts in `scripts/benchmarks/android-camera-scale/`. Build with `sh build.sh /absolute/new-directory` and an installed SDK in `ANDROID_HOME`. Install the resulting debug probe on the test tablet. Run `observe.py --serial SERIAL --camera ID --input 640x360 --output 800x450 --scaled --result run.json` with Python 3. Add `--pattern` for generated geometry or `--delay 45` for deliberate load. A pattern run writes its clip beside the result as `run.h264`; the observer creates the result and clip exclusively before contacting the tablet, so an existing file or a `--result` ending in `.h264` is rejected without changing either file (T1949). The probe names each generated clip `files/pattern-<case UUID>.h264` and reports its name and SHA-256; the observer retrieves only that case's clip, verifies the digest, then removes it from the tablet, and `check_pattern.py` rejects a clip whose digest differs from its report (T1950). Generated patterns always render through the scaler, so both the observer and the probe reject `--pattern` without `--scaled` (T1951); all six recorded pattern trials used the scaled path. Run `check_pattern.py run.json` with Python 3 for a pattern result. Remove `com.blent.scaletrial` after the service retires.

## Production capture integration

T1855 compiled the production CameraCapture, Camera2 lifecycle, EGL scaler and encoder into a shell-restricted camera test package. The production host decoder received 283 and 291 frames on the front lens at 450p and 540p respectively, and 280 and 278 on the rear lens, each in a ten-second trial including startup. Each scoped stop completed the original CameraDevice closure and render-thread retirement. The source checkout supplies the same EGL adapter to the benchmark and the app. Native JaCoCo recorded all executable lines for each of the eleven Java scaler methods and callback entries. Hosted tests additionally exercised restart, failure, API 27 direct capture, and interrupted cleanup. [Pipeline observations and method counts](artifacts/2026-11-29-camera-scale/production-pipeline.json.gz)

T1830 verified the production geometry handshake on both lenses. In eight 12-second captures, the host independently checked each 640×360 source against the requested 180p, 450p, 540p or direct 360p output before admitting the decoder. Each run decoded 337–353 frames including startup. The p95 inter-frame gap was 37–38 ms. All three live tuning phases received acknowledgements in every run. The host CLI also published I420 to real Linux loopback devices. FFmpeg read 120 frames at 320×180 from the front lens and 120 at 800×450 from the rear. A shell-restricted package hosted the tablet camera during these trials.

The tablet lists two distinct AVC encoders, each also listed under an OMX alias. Both reject 2560×1440 (1440p, QHD) and 3840×2160 (2160p, 4K UHD) at every integer frame rate from 5 through 30. Both advertise 1920×1080 throughout that range. Higher output needs separate hardware qualification under T1831. [Host, virtual-camera and codec observations](artifacts/2026-11-29-camera-scale/exported-profiles.json.gz)

T1856 ran the shared Android coverage gate against the scaler. The Java compiler contributes 11 method records including the frame callback. The hosted camera report had 0 of 11 at the threshold. The matching on-device instrumented build had 11 of 11 at 100% executable lines. The two builds have different class identities and their execution files were evaluated separately. The source complexity check measured 1–8 per method or callback.

T1864 exercised both HD fallback directions on the front and rear cameras. Both lenses offer 720p and 1080p natively, so the isolated test adapter hid only the requested native output in four trials. In the four control trials it exposed the unchanged camera size list. Each run used the production selector, encoder, transport and host decoder. The receiver confirmed the source and encoded sizes in all eight trials, and each run acknowledged all three live image-control phases.

| Capture → output | Lenses tested | Decoded frames in 12 s (front / rear) | Sustained fps (front / rear) | p95 inter-frame gap ms (front / rear) |
| --- | --- | --- | --- | --- |
| 720p → 720p direct | Both | 336 / 342 | 30.26 / 30.09 | 40 / 41 |
| 1080p → 720p scaled | Both | 348 / 339 | 29.86 / 30.08 | 42 / 40 |
| 1080p → 1080p direct | Both | 353 / 342 | 30.04 / 30.11 | 50 / 41 |
| 720p → 1080p scaled | Both | 347 / 339 | 30.14 / 30.05 | 58 / 38 |

FFmpeg also read 120 live I420 frames from the front virtual camera at 1920×1080 and 120 from the rear at 1280×720, both through the scaled path. The measurements qualify these source/output pairs on the tested tablet. The regular Android test independently checks native precedence and rejection of unavailable GPU inputs or encoder geometry/rate. [HD trials and virtual-camera observations](artifacts/2026-11-29-camera-scale/hd-fallbacks.json.gz)

## Live 1080p host rotation

T1577 compared optimized release builds of the same host probe. Only the host rotation implementation differed, using the sources immediately before and after T1678. The rear camera streamed native 1920×1080 at 30 fps with adaptive bitrate enabled. Each build ran twice per orientation, reversing order on the second pass. The shell-restricted tablet package retained the production feedback duration for every 30th acknowledged packet. It recorded the duration before copying the scalar into test storage. The installed display remained active.

| Effective rotation | Host CPU ms per decoded frame, old → current | Tablet median feedback ms, old → current | Tablet p95 feedback ms, old → current |
| --- | --- | --- | --- |
| 0° | 16.92 → 16.69 | 3.66 → 3.82 | 4.95 → 4.44 |
| 90° | 16.20 → 14.80 | 3.79 → 3.73 | 4.26 → 4.19 |
| 180° | 21.92 → 18.22 | 3.67 → 3.31 | 4.51 → 5.18 |

The twelve 12-second runs produced 4,093 decoded frames and 132 tablet feedback samples. CPU includes the host probe and its children, including FFmpeg and session startup and cleanup. The current build used 8.6% less host CPU per decoded frame at 90° and 16.9% less at 180° in this sample. Maximum resident size reported by GNU time ranged from 88.0 to 89.6 MiB. Both builds sustained 30.08–30.15 fps from first to last published frame. All twelve sessions stayed at the requested 3,000 kbit/s target. The 180° p95 feedback duration increased in this sample. These runs do not establish a consistent acknowledgement-latency or memory improvement. [Trial timestamps, CPU, memory and tablet feedback](artifacts/2026-11-29-camera-scale/rotation-feedback.json.gz)

T1869 measured 128 host acknowledgements with the same release allocator counter. Assembling the sequence and live command previously allocated 128 times for 3,328 bytes. The fixed 26-byte reply allocated zero bytes in all 128 iterations. The Rust wire oracle checks all 26 bytes against independently specified values. Android continues to read the sequence and command from the same response.

T1870 replayed 128 incoming camera packets, cycling 256, 1, 64 and 8 KiB in that order. The release allocator counter recorded 128 allocations and 10,780,672 cumulative allocated bytes before reuse. Connection-owned storage required one allocation of 262,144 bytes for the same packets. Each connection can retain up to 2 MiB until retirement. Growth uses powers of two and only the admitted payload is initialized and borrowed. Tests cover increasing and alternating lengths, truncation, cancellation and safe reuse. The 174 host camera cases passed with accessory transport enabled.

## Linux decoder pipe

T1590 compared the default 64 KiB FFmpeg output pipe with a 1 MiB pipe on the same physical rear camera. Both capacities used the same release executable. The observation wrapper read the kernel pipe capacity and executed FFmpeg. Two 12-second trials per capacity and output reversed test order. Context switches and CPU include the host probe and its children, including startup and cleanup. A pipe fill does not correspond to a fixed number of context switches.

| Output | Context switches per decoded frame, 64 KiB → 1 MiB | CPU ms per decoded frame, 64 KiB → 1 MiB |
| --- | --- | --- |
| 720p | 16.66 → 15.03 | 8.67 → 8.04 |
| 1080p | 19.12 → 15.95 | 15.85 → 14.59 |

These trials used Linux 64 KiB default and 1 MiB maximum pipe capacities. A 1 MiB pipe can hold up to 960 KiB more kernel data per connection. The 720p and 1080p trials each used a decoded frame larger than 1 MiB. The new Linux default requests the larger pipe for those frames, keeps the kernel capacity for smaller frames, and accepts a user ceiling or a lower kernel grant. [Decoder pipe observations](artifacts/2026-11-29-camera-scale/decoder-pipe.json.gz)

Four further 12-second captures exercised the production capacity setting. FFmpeg observed an actual 64 KiB pipe with a 1 KiB requested ceiling and 1 MiB with a 1,024 KiB ceiling at both 720p and 1080p. A 1 KiB request therefore preserved the existing larger kernel default. The 176 host camera cases passed. LLVM coverage recorded 11 of 12 executable lines for each of the Linux configuration and growth functions. Their measured cyclomatic complexities were 2 and 5.
