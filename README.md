# ffdash

A terminal UI for batch VP9/AV1 video encoding with hardware acceleration, real-time progress monitoring, and full control over quality settings. Made to work as a dashboard over SSH.

https://github.com/user-attachments/assets/f7551d5f-fe6c-4a13-81e2-92a5e2bb42c2

[![GitHub Release](https://img.shields.io/github/v/release/bcherb2/ffdash)](https://github.com/bcherb2/ffdash/releases)
![License](https://img.shields.io/badge/license-MIT-blue.svg)
![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-lightgrey.svg)

## Why ffdash?

- **Batch processing** - Encode entire directories with parallel workers, adjustable on the fly
- **Hardware acceleration** - QSV, VA-API (Intel/AMD) and NVENC (NVIDIA >= Ada Lovelace) for fast encodes
- **Auto-VMAF calibration** - Automatically tune quality to hit a target VMAF score
- **Encoding profiles** - Save and load encoding presets for different use cases
- **Live dashboard** - Real-time ETA, throughput, queue progress, and system stats
- **Full tunability** - Rate control modes, quality presets, filters, GOP settings, audio options
- **Keyboard-first** - Fast navigation, built-in help, SSH-friendly, mouse support
- **Dry-run preview** - See exact FFmpeg commands before encoding

![stats](https://github.com/user-attachments/assets/44fa1a89-e541-4557-9dc0-81463c5567e5)

### Why VP9/AV1?

**VP9** delivers 20-50% smaller files than H.264 at equivalent quality. **AV1** is the next-generation codec offering slightly better compression than VP9. Both are open-source, royalty-free, and natively supported by YouTube, all modern browsers, and media servers like Plex and Jellyfin.

Typical file sizes:
- **1080p TV episode**: ~200-400 MB
- **4K HDR Blu-ray film**: ~10-15 GB (higher for grain-heavy content)

## Prerequisites

### Required

**Rust 1.85+** (edition 2024):
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source ~/.cargo/env
rustc --version  # Should show 1.85.0 or higher
```

**FFmpeg** with VP9/AV1 support (tested with v8.0):
```bash
# Ubuntu/Debian
sudo apt update && sudo apt install ffmpeg

# macOS (or Linux with brew)
brew install ffmpeg
```

**Or install both automatically:**
```bash
make deps
```

### Optional (Hardware Encoding)

| Platform | Requirements |
|----------|-------------|
| **Intel QSV** | Linux, `/dev/dri` device mapped, Intel HD 5000+ or Arc GPU |
| **Intel/AMD VA-API** | Linux, `/dev/dri` device mapped, Mesa VAAPI drivers |
| **NVIDIA NVENC** | Linux, CUDA drivers, Ada Lovelace+ (RTX 4000 series or newer) |

Verify hardware support:
```bash
ffdash check-vaapi                    # Intel/AMD VA-API
ffmpeg -encoders | grep -E "vp9|av1"  # List available VP9/AV1 encoders
```

## Installation

### Pre-built binaries

Download from [GitHub Releases](https://github.com/bcherb2/ffdash/releases):
- **Linux**: `ffdash-x86_64-unknown-linux-gnu.tar.gz`
- **macOS (Intel)**: `ffdash-x86_64-apple-darwin.tar.gz`
- **macOS (Apple Silicon)**: `ffdash-aarch64-apple-darwin.tar.gz`
- **Windows**: `ffdash-x86_64-pc-windows-msvc.zip`

### Package managers

```bash
# Arch Linux (AUR)
yay -S ffdash-bin

# macOS or Linux (Homebrew)
brew tap bcherb2/ffdash
brew install ffdash
```

### Build from source

```bash
git clone https://github.com/bcherb2/ffdash.git
cd ffdash
make release
sudo make install   # Installs to /usr/local/bin
```

### Verify installation

```bash
ffdash check-ffmpeg   # Verify FFmpeg is configured correctly
ffdash --help         # Show all commands
```

## Quick Start

### Basic usage

```bash
# Launch TUI and scan current directory
ffdash

# Launch TUI and scan a specific directory
ffdash /path/to/videos

# Preview FFmpeg commands without encoding
ffdash dry-run /path/to/video.mp4
```

### TUI navigation

| Key | Action |
|-----|--------|
| `S` | Start encoding |
| `SPACE` | Toggle pending / skipped (failed → skipped) |
| `C` | Open config |
| `H` | Show help |
| `T` | Toggle stats view |
| `R` | Rescan directory |
| `Q` | Quit (confirms if encoding) |
| `X` | Clear state and exit |
| `↑↓` | Navigate queue |
| `Tab` | Cycle active jobs |
| `[`/`]` | Adjust workers |

### Configuration

Generate a config file to customize defaults:
```bash
ffdash init-config
# Creates ~/.config/ffdash/config.toml
```

Example configuration:
```toml
[startup]
autostart = false      # Wait for manual start
scan_on_launch = true  # Scan directory on launch

[defaults]
profile = "1080p Shrinker"      # Default encoding profile
max_workers = 1                 # Concurrent encode jobs
```

See [CONFIG.md](CONFIG.md) for all options.

## Auto-VMAF Quality Calibration

Automatically calibrate encoder quality to achieve a target VMAF perceptual quality score.

**How it works:**
1. Before encoding, analyze 1-5 short sample windows (~10s each) from your video
2. Measure VMAF quality and adjust encoder settings iteratively
3. Encode the full file once quality meets your target

**Configuration** (in TUI Config screen):
- **Enable Auto-VMAF**: Checkbox to enable calibration
- **Target VMAF**: Desired quality score (default: 93.0, range: 0-100)
  - 80+ = broadcast quality
  - 90+ = high quality (recommended)
  - 95+ = near-transparent
- **Quality Step**: CRF/quality adjustment per iteration (default: 2)
- **Max Attempts**: Maximum calibration iterations (default: 3)

**Supported modes:**
- ✅ Software: CQ (constant quality), CQCap (CQ + max bitrate)
- ✅ Hardware: CQP mode only
- ❌ VBR/CBR modes not supported

**Performance:** Adds ~10% overhead via sparse sampling (60s total analysis budget, evaluates 1 frame/sec).

**Status display:** Shows "Calibrating" during analysis, displays achieved VMAF in results column.

Please be familiar with VMAF and how it works.  There can be some differences between scores of older or highly compressed / low-res footage - I assume this is because of the objectively low quality being used as a reference.

See [docs/AUTO_VMAF.md](docs/AUTO_VMAF.md) for detailed algorithm and advanced settings.

## Command Reference

### TUI Mode (default)

```bash
ffdash [OPTIONS] [DIRECTORY]

Options:
  --autostart       Start encoding immediately after scan
  --no-autostart    Wait for manual start (overrides config)
  --scan            Scan directory on launch (overrides config)
  --no-scan         Start with empty dashboard
```

### Utility Commands

```bash
ffdash check-ffmpeg           # Verify FFmpeg installation
ffdash check-vaapi            # Test VA-API hardware encoding support
ffdash doctor [DIR]           # Can this host run a profile into DIR? (exit 1 if not)
ffdash init-config            # Create/show config file location
ffdash probe FILE             # Get video duration (--json: full stream info)
ffdash scan FILE|DIR          # List detected video files and planned outputs
ffdash dry-run FILE|DIR       # Preview FFmpeg commands
ffdash encode FILE|DIR        # Encode every pending file, one at a time (headless)
ffdash encode-one FILE|DIR    # Encode only the first pending file (= encode --limit 1)
ffdash profiles list|show|export|import|delete|diff|validate
```

- `check-ffmpeg` exits 1 if `ffmpeg` or `ffprobe` is missing. `check-vaapi` exits 1 if any preflight check (platform, GPU, VAAPI VP9, FFmpeg `vp9_vaapi`) fails; HuC firmware is informational only.
- `check-vaapi --test-encode` encodes a synthetic 1-second test source on the detected render node, so no sample file is needed. Set `FFDASH_SAMPLE_INPUT=/path/to/video` to hardware-decode and encode a real file instead. The result is printed but does not change the exit code.
- `scan`, `dry-run`, `encode` and `encode-one` pick the profile from `--profile NAME`, else the `FFDASH_PROFILE` environment variable, else `defaults.profile` in your config (`--profile-file FILE` loads a profile JSON instead). An unknown profile is an error that lists every valid profile name (exit code 2); an unreadable saved profile (corrupt JSON, permissions, broken symlink) fails with the file's path. There is no silent fallback to another profile.
- `dry-run` prints the same FFmpeg command(s) the encode would run for that profile, shell-quoted so a line can be pasted into a shell: the real encoder, the profile's output container, and both passes (joined by `&& \`) for two-pass (software VP9) profiles. Skipped files print `# skipped <input>: <reason>`. Profiles with Auto-VMAF recalibrate quality at encode time, so their final command can differ.

## Scripting & automation

Everything below is for running ffdash from cron, scripts or agents. The TUI is unaffected by it.

### Job flags

`scan`, `dry-run`, `encode` and `encode-one` share these flags:

| Flag | Effect |
|------|--------|
| `--profile NAME` | Profile to use (beats `FFDASH_PROFILE`, which beats `defaults.profile`) |
| `--profile-file FILE` | Load the profile from a JSON file (e.g. from `ffdash profiles export`); can't be combined with `--profile`, and `FFDASH_PROFILE`/`defaults.profile` are ignored |
| `--output-dir DIR` | Write outputs to `DIR` instead of next to each input |
| `--filename-pattern PAT` | Output name template (`{basename}`, `{filename}`, `{profile}`, `{ext}`); default `defaults.filename_pattern` |
| `--container webm\|mp4\|mkv\|avi` | Override the profile's container |
| `--hw` / `--no-hw` | Force hardware / software encoding for this run |
| `--skip-vp9-av1` / `--no-skip-vp9-av1` | Override `defaults.skip_vp9_av1` |
| `--overwrite` | Re-encode files whose output already exists |
| `--json` | Machine-readable output (see [JSON output](#json-output)) |

`--log-dir DIR` works on every subcommand (see **Logs** below).

### Headless batches: `encode`

```bash
ffdash encode /media/incoming --profile "1080p Shrinker" --json > run.ndjson
ffdash encode /media/incoming --limit 5          # start at most 5 jobs
```

`encode` runs every pending job of the tree **sequentially** and continues past failures. There is no `--workers` flag. `--limit` and the hook flags exist only on `encode`; `encode-one` is `encode --limit 1` without hooks. A cron entry that also accepts "nothing to do":

```cron
0 2 * * * ffdash encode /media/incoming --json --log-dir /var/log/ffdash >> /var/log/ffdash/run.ndjson || [ $? -eq 3 ]
```

- **Lock:** a run takes an exclusive lock on `<DIR>/.ffdash.lock` (for a single FILE, its directory). A second `encode`/`encode-one` on the same tree exits `75` immediately. If the lock file can't be created there (permission denied, read-only filesystem), it goes in `--output-dir` instead. The lock file is left in place; it is released when the process exits. The TUI does not take this lock, so don't point the TUI and a batch at the same tree at the same time. Locks on NFS/SMB are not reliable. Windows has no lock.
- **Janitor:** with the lock held, `.ffdash_tmp_*` files older than 1 hour (left by a crash) are deleted from the tree and from the top level of `--output-dir`, and listed in `run_started.janitor_removed` (Linux/macOS only).
- **Logs:** subcommands log to `--log-dir DIR`, default `$XDG_STATE_HOME/ffdash/logs` (Linux: `~/.local/state/ffdash/logs`). `ffdash.log` there is the main log; lines written during a job are tagged `[job <first 8 hex of the id>]`. Each job also gets `jobs/<job_id>.log` with its FFmpeg command and full FFmpeg stderr. The TUI keeps logging to `./ffdash.log`. There is no rotation.
- **Hooks:** `--on-job-done CMD` runs after each job; `--on-queue-drained CMD` runs when the run ends with exit 0, 1 or 3 (not on a signal or lock exit). `CMD` is split like a shell would (quotes work) but is **not** run through a shell. The hook gets the event's JSON line on stdin plus `FFDASH_EVENT` and `FFDASH_SCHEMA=1` in its environment; its output goes to the main log. A hook is killed after `--hook-timeout SECS` (default 60). Hooks run one at a time and never change ffdash's exit code.

```bash
ffdash encode /media/incoming --on-queue-drained "/usr/local/bin/notify --channel encodes"
ffdash encode /media/incoming --on-job-done /usr/local/bin/ffdash-job-done
```

```sh
#!/bin/sh
# /usr/local/bin/ffdash-job-done: stdin is the job_finished line
jq -r '"\(.outcome) \(.input) (\(.elapsed_s | floor)s)"' | logger -t ffdash
```

### Recipes

Copy-paste starting points for scripts and agents (the `jq` ones need [jq](https://jqlang.org)):

```bash
# Pre-flight: doctor exits 1 if this host can't run the profile into /media/out
if ! ffdash doctor /media/out --profile "1080p Shrinker" --json > doctor.json; then
  jq -r '.checks[] | select(.status == "fail") | "\(.name): \(.message)"' doctor.json; exit 1
fi

# How many files would be encoded?
ffdash scan /media/incoming --json | jq -s 'map(select(.status == "pending")) | length'

# Run the planned FFmpeg command(s) for one file yourself
ffdash dry-run /media/incoming/movie.mkv --json | jq -r '.commands[] | @sh' | sh -e

# Try a tweaked profile without saving it
ffdash profiles export "1080p Shrinker" -o tweak.json   # edit tweak.json, then:
ffdash dry-run /media/incoming --profile-file tweak.json

# After a run: outcome, then the failed inputs and their job logs
tail -1 run.ndjson | jq '{exit_code, done, failed, skipped}'
jq -r 'select(.event == "job_finished" and .outcome == "failed") | "\(.input)\t\(.log)"' run.ndjson

# Live progress while encoding
ffdash encode /media/incoming --json \
  | jq --unbuffered -r 'select(.event == "job_progress") | "\(.job_id[:8]) \(.status) \(.pct | floor)%"'
```

A wrapper that treats "nothing to do" and "previous run still going" as success:

```sh
#!/bin/sh
ffdash encode /media/incoming --json --log-dir /var/log/ffdash >> /var/log/ffdash/run.ndjson
rc=$?
case $rc in
  0|3|75) exit 0 ;;                                  # done, nothing to do, or locked
  1) echo "ffdash: some jobs failed" >&2; exit 1 ;;  # see job_finished lines / job logs
  *) exit $rc ;;                                     # 2 usage, 128+N signal
esac
```

### Profiles from the command line

```bash
ffdash profiles list [--json]                 # builtins, saved profiles, shadowing, corrupt files
ffdash profiles show NAME [--json]
ffdash profiles export NAME [-o FILE [--force]]
ffdash profiles import FILE [--name NAME] [--replace] [--json]
ffdash profiles delete NAME [--json]
ffdash profiles diff A B [--json]             # path: a → b per difference; exit 0 either way
ffdash profiles validate NAME... [--json]     # pre-flight parameter check
```

`import` rejects names that are empty, longer than 64 characters, contain `/`, `\` or control characters, start with `.`, or match a built-in name, and never replaces a saved profile with a different name that maps to the same file (`Foo Bar` vs `foo_bar`). Built-in profiles cannot be deleted.

### Exit codes

| Code | Meaning |
|------|---------|
| `0` | success |
| `1` | failure: a job failed, scan/IO error, doctor not ready, invalid profile in validate, import/export conflict |
| `2` | usage: bad flags, unknown or unreadable profile, bad --profile-file, invalid profile name or file |
| `3` | nothing to do: no video files or no pending jobs (encode, encode-one) |
| `75` | another ffdash run holds the lock (encode, encode-one) |
| `128+N` | terminated by signal N: 129 HUP, 130 INT, 143 TERM |

`ffdash --help` prints the same table. `scan` and `dry-run` on an empty tree exit 0.

### JSON output

With `--json`, stdout carries only JSON: one compact object per line, every object starting with `"schema": 1`. Human messages and warnings go to stderr. Every key is always present (`null` when there is no value); durations are `*_s` seconds, sizes `*_bytes`, timestamps RFC 3339 UTC. Paths are printed as found under the directory you passed (pass an absolute path to get absolute paths). `job_id` is new on every invocation; match jobs across runs by `input`. New keys may be added under schema 1; renaming or removing a key, or changing its meaning, bumps the schema.

| Command | Output |
|---------|--------|
| `scan --json` | one line per job: `job_id, input, output, profile, status` (`pending`/`skipped`), `skip_reason` (`output_exists`, `same_as_input`, `already_target_codec`), `skip_detail, duration_s, input_bytes` |
| `dry-run --json` | one line per job: `job_id, input, output, profile, status, skip_reason, encoder, commands` (argv arrays, `[]` if skipped), `vmaf_calibration` |
| `probe --json` | `file, duration_s, size_bytes, bitrate_bps, format_name, video_codec, width, height, fps, pix_fmt, bit_depth, color_transfer, hdr, streams[{index, kind, codec, language, channels, attached_pic}]` |
| `init-config --json` | `path, created, config` |
| `profiles list --json` | `profiles[{name, source` (`builtin`/`internal`/`saved`)`, file, shadows, error}]` |
| `profiles show --json` | `name, source, file, profile` (the saved-profile format) |
| `profiles import/delete --json` | `action, name, file` |
| `profiles diff --json` | `a{name, source}, b{name, source}, changes[{path, a, b}]` |
| `profiles validate --json` | `total, valid, invalid, results[{profile, valid, errors}]` |
| `doctor --json` | `ready, checks[{name, status` (`ok`/`warn`/`fail`)`, message}], facts{...}` |

`encode --json` and `encode-one --json` stream events. Every line has `schema, seq, ts, run_id, event`:

| `event` | Extra fields |
|---------|--------------|
| `run_started` | `root, profile, total, pending, skipped, limit, log_dir, pid, janitor_removed` |
| `job_skipped` | `job_id, input, output, skip_reason, skip_detail` |
| `job_started` | `job_id, input, output, index` (1-based)`, of` |
| `job_progress` | `job_id, status` (`calibrating`/`running`)`, pct, out_time_s, speed, fps, eta_s` |
| `job_finished` | `job_id, input, output, outcome` (`done`/`failed`/`cancelled`)`, error, elapsed_s, input_bytes, output_bytes, log` |
| `run_finished` | `done, failed, cancelled, skipped, not_started, exit_code, elapsed_s, error` |

`seq` starts at 1 and goes up by one per line. `run_started` comes first unless the run stops before scanning (lock held, log dir or scan error). `run_finished` is the last line for exits 0, 1, 3, 75 and 128+N; a usage error (exit 2) prints nothing on stdout, and a missing `run_finished` means ffdash was killed. Each `job_started` is followed by exactly one `job_finished` before the next. `job_progress` comes at most once a second per job, plus once per status change; `eta_s` is a naive estimate (`null` while calibrating). `tail -1 run.ndjson` gives the outcome.

### Signals

`encode`, `encode-one` and the TUI shut down cleanly on SIGTERM, SIGHUP and SIGINT (Linux/macOS). Running FFmpeg processes are asked to stop (SIGTERM, then SIGKILL after ~2s if they don't), partial temp outputs are removed, nothing half-encoded is published, and ffdash exits with `128 + signal` (`143`, `129`, `130`); with `--json` the interrupted job ends `cancelled` and `run_finished` carries that exit code. The TUI also saves `.enc_state` (interrupted jobs are marked failed, "cancelled") and restores the terminal before exiting; in the TUI, temp cleanup completes when the workers finish within the shutdown drain window (~5s), otherwise the leftover `.ffdash_tmp_*` file is simply ignored by the next `scan`. A second signal exits immediately.

## Docker

Build the image (requires local binary first):
```bash
make docker-build
```

### Run with Intel/AMD VA-API

```bash
docker run -it --rm \
  --device /dev/dri:/dev/dri \
  -v /path/to/videos:/videos \
  ffdash:latest ffdash /videos
```

### Run with NVIDIA NVENC

```bash
docker run -it --rm \
  --gpus all \
  -e NVIDIA_DRIVER_CAPABILITIES=compute,utility,video \
  -v /path/to/videos:/videos \
  ffdash:latest ffdash /videos
```

### SSH access (optional)

Add `-p 2223:22 -e SSH_PASSWORD=yourpassword` to enable SSH into the container.

## FAQ

**I changed settings but they didn't apply to my encode?**

If a queue is already built, you need to rescan (`R`) to apply new settings. This is similar to how Handbrake's queue works.

**How do I verify hardware encoding is active?**
- Help screen shows what hardware acceleration is available
- The TUI writes `ffdash.log` to the directory where `ffdash` is launched (subcommands use `--log-dir`, see [CONFIG.md](CONFIG.md#logs))
- Use tools like `nvidia-smi` or `intel_gpu_top` to verify utilization
- It should be *very* obvious - CPU encoding will take HOURS for most films


**What quality settings should I use?**

I almost always use AV1 with QSV encoder on slowest (1) with a quality of between 80 and 140, depending on the resolution, quality, etc.

**Can I pause and resume encoding?**

Yes. Press `Q` to quit - if encodes are running, you'll be asked to confirm. Progress is saved to `.enc_state` in each directory. Run `ffdash` again to resume where you left off.

**Why aren't my video files showing up?**

Supported formats: `.mp4`, `.mkv`, `.avi`, `.mov`, `.webm`, `.flv`, `.m4v`

Files named `.ffdash_tmp_*` are in-progress (or crash-leftover) encode outputs and are never picked up as inputs.

Press `R` to rescan the directory after adding files.

**Why am I having issues encoding this Blu-ray?**

- Use mkv filetypes for Blu-rays
- In my experience most issues are either audio related, or color depth.  Start in passthru and change settings from there.
- Logs will pass through ffmpeg errors

**How much faster is hardware encoding?**

Way faster than software encoding. Quality may be slightly lower at equivalent bitrates, so consider increasing bitrate by ~20% when using hardware encoding.
In rare cases, you may want to use software encoding for AV1.  You may want to do this for maximum compression, or to use the software-only film-grain options.

**Getting errors on 5+ channel audio?**

Likely need to increase the audio bitrate, or force downmixing into stereo.  Passthru may also be your best option if using something like TrueHD audio.

**The TUI looks broken over SSH**

Ensure your terminal supports 256 colors and your `TERM` variable is set correctly:
```bash
export TERM=xterm-256color
```

## Troubleshooting

| Problem | Solution |
|---------|----------|
| "No hardware devices detected" | Verify `/dev/dri` exists (VA-API) or `--gpus all` is set (NVENC) |
| Encoding fails immediately | Run `ffdash dry-run` and test the command manually with `ffmpeg` |
| "unknown profile" / "could not be read" (exit 2) | Pass `--profile` (or set `FFDASH_PROFILE` / `defaults.profile`) to one of the listed names, or fix or remove the saved profile file named in the error |
| "another ffdash run holds ..." (exit 75) | Another `encode` is working on that tree; wait for it, or check the pid in `.ffdash.lock` |
| Wrong encoder selected | Check hardware toggle in Config screen (`C`) |
| Slow performance | Press `]` to add workers, or enable hardware encoding |

Validate FFmpeg capabilities:
```bash
# VP9 encoders
ffmpeg -h encoder=libvpx-vp9    # Software VP9
ffmpeg -h encoder=vp9_vaapi     # VA-API VP9

# AV1 encoders
ffmpeg -h encoder=libsvtav1     # Software AV1 (SVT-AV1)
ffmpeg -h encoder=av1_qsv       # Intel Quick Sync AV1
ffmpeg -h encoder=av1_nvenc     # NVIDIA NVENC AV1
ffmpeg -h encoder=av1_vaapi     # VA-API AV1
```



#### Encoding
- [x] VP9 software encoding (libvpx-vp9)
- [x] AV1 software encoding (SVT-AV1)
- [x] Intel QSV hardware encoding (VP9, AV1)
- [x] Intel/AMD VA-API hardware encoding (VP9, AV1)
- [x] NVIDIA NVENC hardware encoding (AV1)
- [x] Auto-VMAF quality calibration
- [x] Two-pass encoding
- [x] HDR passthrough and tonemapping (uses FFmpeg Hable)
- [ ] AMD AMF encoding (not tested)

#### Audio
- [x] Audio passthrough (copy)
- [x] Opus, AAC, AC3, Vorbis encoding
- [x] Stereo downmix option
- [x] Secondary AC3 track for compatibility

#### Interface
- [x] Real-time progress dashboard
- [x] Parallel encoding workers
- [x] Save/load encoding profiles
- [x] Dry-run command preview
- [x] Built-in help system
- [x] Mouse support
- [ ] Notification webhooks
- [ ] Web TUI

#### Workflow
- [x] Batch directory scanning
- [x] Resume interrupted encodes
- [x] Skip/unskip files in queue
- [x] Per-directory state persistence
- [ ] Watch mode (auto-encode new files)
- [ ] Post-encode scripts/hooks
- [ ] Better way to build queue




## Known Limitations

- Hardware encoding (QSV/VA-API/NVENC) requires Linux; Win/macOS are untested
- AMD VA-API support depends on Mesa driver version and GPU generation (AMD is untested)
- NVENC behavior varies by driver version and GPU architecture
- Blu-ray MKVs with complex stream layouts may show inaccurate ETA/progress (file size is accurate)

## Contributing

Contributions are welcome! Please:

1. Fork the repository
2. Create a feature branch
3. Run `cargo test` before submitting
4. Open a pull request

## License

MIT. See [LICENSE](LICENSE).
