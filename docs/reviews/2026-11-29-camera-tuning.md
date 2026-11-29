# Live Auto and Manual camera tuning

T1827 / T1853. On the RugKing Pad 2 Pro, eight direct USB ADB runs each completed a 24-second camera capture in three eight-second phases. Four used the saved default controls, four started and ended with an explicit Manual exposure. Both lenses delivered frames and acknowledged settings through every phase. Original camera scope and temporary ADB routes retired. The same display service remained active, with both existing display routes intact.

| Manual setting | Center luma, Manual → Auto → Manual | Black pixels % | White pixels % |
| --- | --- | --- | --- |
| Front −1 EV | 74.6 → 120.0 → 74.3 | 16.9 → 10.2 → 17.0 | 0.4 → 1.0 → 0.4 |
| Front +1 EV | 166.3 → 127.3 → 166.5 | 5.4 → 9.5 → 5.5 | 4.1 → 1.3 → 4.2 |
| Rear −1 EV | 45.6 → 94.0 → 46.1 | 0 → 0 → 0 | 0 → 0 → 0 |
| Rear +1 EV | 96.2 → 96.2 → 96.1 | 0 → 0 → 0 | 0 → 0 → 0 |

Center luma uses the central quarter of a sampled 32×32 grid of the received 640×480 picture. Black and white are Y ≤18 and ≥233 respectively. On the front negative bracket, the mean horizontal neighbor difference rose from 4.8 to 7.7 luma units, and returned to 4.8. This contrast measure also responds to noise. The front negative and positive brackets and rear negative bracket settled by the second one-second bucket after switching to Auto. The application starts Auto from neutral sensor controls. Bracket results include that reset and device AE. They do not isolate the gain attributable to Blent feedback alone.

At default settings, front center luma ranged from 123.7 to 125.1 across phases, rear from 99.7 to 101.2. Under direct ADB, each run decoded 696–708 frames, including startup, with p95 inter-frame gaps of 36–40 ms and a maximum of 49 ms. Sensor timestamps were unavailable at the host output. Delivery gaps cannot identify exactly which upstream stage dropped a frame. Host process-tree CPU ranged from 2.45 to 4.71 seconds per 24-second observation, including FFmpeg, sampling and host adjustments. Peak RSS was 61.5–64.5 MiB. Total run CPU covers both modes.

The first eight runs traversed a benchmark proxy that split desktop feedback into eight-byte writes. Three stopped delivering well before the last phase ended. All eight direct runs completed without an unexpected camera EOF. The original trials also overlapped other host tests, so these first observations alone could not attribute the interruptions. Per-second statistics and received frame timestamps are preserved, with no camera pictures. [Observations](artifacts/2026-11-29-camera-tuning/observations.json.gz)

The permanent controller tests exercise repeatable bright, dim, backlit and alternating input as well as missing sensor controls. The tablet trials exercised real exposures and received images in its existing surroundings. Controlled physical backlighting and a repeatable change in room illumination remain outstanding.

Reproduce with `cargo run -p blent --example camera-feedback-probe -- --serial SERIAL --lens front --width 640 --height 480 --seconds 24 --image-mode manual --exposure=-100 --shadow-mode off --compare-tuning`. The probe rejects a comparison missing confirmed settings or recent frames in any phase.

## Feedback proxy crossover

T1851 repeated four pairs under the same 24-second exposure protocol. The rear order was direct/proxy/proxy/direct and the front order was proxy/direct/direct/proxy. All four direct runs delivered through the final phase, with zero unexpected generation endings. All four runs through the original proxy encountered at least one unexpected generation end (3, 2, 2 and 1 respectively). One proxy run lost output after 10.2 seconds and exhausted its three generations. The other three recovered. The zero-stall probe now connects directly. The optional delay injector forwards a complete available 26-byte feedback message in one write; the old eight-byte scratch buffer split it into four. This reproduced the measurement-path problem without changing production retry or freshness policy. [Crossover observations](artifacts/2026-11-29-camera-tuning/crossover.json.gz)
