# ybcm

Fast, headless CLI music player written in Rust for AI Agents, streaming audio directly in real time from **YouTube** and **Bilibili** (no local audio file downloads).

## Features
- **Instant startup**: Minimal-dependency Rust binary (< 1ms CLI cold start, ~1 MB PSS daemon).
- **Built-in Agent Skill**: Run `ybcm guide` or `ybcm --guide` for a complete, self-contained usage manual for AI Agents.
- **Direct real-time streaming**: Streams pure audio via `mpv` (`--no-video --ytdl-format=bestaudio/best`) in memory without downloading files to disk.
- **YouTube & Bilibili**: Parallel search across both platforms (`yt-dlp` for YouTube, Bilibili public search API with automatic `buvid3` for Bilibili).
- **Full player controls**: Search, play/pause/resume/toggle/stop, next/prev, seek, volume, candidate queue (`add`, `--next`, `queue list/remove/move/clear`), play modes (`sequential`, `loop`, `single`, `shuffle`), and continuous **Radio** mode (`ybcm radio [query]`) with automatic queue refill.
- **Agent-friendly**: Global `--json` structured output and semantic exit codes.

## Requirements
- `mpv`
- `yt-dlp`
- `curl`

## Build
```bash
cargo build --release
```

## Quick Start
```bash
ybcm guide
ybcm search "LiSA 紅蓮華" --limit 5 --json
ybcm play --from-search 1 --json
ybcm radio --json
ybcm mode shuffle --json
ybcm status --json
```
