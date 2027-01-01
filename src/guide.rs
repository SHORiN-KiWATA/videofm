pub const AGENT_GUIDE: &str = r#"# ybcm — AI Agent Music Player Guide (Built-in Skill)

`ybcm` is a fast, headless CLI music player designed for AI Agents. It streams audio directly in real time (no file downloads) from **YouTube** and **Bilibili** via a lightweight on-demand background daemon + `mpv`.

## Quick Rules for AI Agents
- Always pass `--json` when you need structured output to parse track IDs, queue indices, or playback status.
- Queue indices and search result indices are **1-based** (`1` = first item).
- The background daemon starts automatically on the first playback/queue command; you do not need to start it manually.
- Streaming happens live over HTTP/HTTPS in memory; no audio files are saved to disk.

## Core Workflow
1. **Search first** when the user wants options or a specific version:
   `ybcm search "LiSA 紅蓮華" --source all --limit 5 --json`
2. **Play or enqueue** by search index, keyword, or direct URL/BV id:
   - Play 1st search result: `ybcm play --from-search 1 --json`
   - Play directly by keyword: `ybcm play "夜に駆ける" --source yt --json`
   - Play a Bilibili video: `ybcm play "BV1HaCazXEhL" --json`
   - Add to candidate queue: `ybcm add --from-search 2 --json`
   - Insert right after current track: `ybcm add "unravel" --next --json`
3. **Start Radio (random continuous playback)**:
   - Topic radio: `ybcm radio "动漫燃曲" --source all --json`
   - Surprise random radio (no query): `ybcm radio --json`
   - Stop radio auto-refill (keeps queue): `ybcm radio stop --json`

## Command Reference

### Discovery
- `ybcm search <query> [--source yt|bili|all] [--limit N] [--json]`
  Search YouTube and/or Bilibili. Results are cached for `--from-search N`.

### Playback Control
- `ybcm play [query|url|bvid] [--source yt|bili] [--index N] [--from-search N] [--json]`
  Resume if no args; play queue item `--index N`; play cached search item `--from-search N`; or search/resolve and play immediately.
- `ybcm pause [--json]` — Pause playback.
- `ybcm resume [--json]` — Resume playback.
- `ybcm toggle [--json]` — Toggle play/pause.
- `ybcm stop [--json]` — Stop current track (keeps queue).
- `ybcm next [--json]` — Skip to next track (respects mode & radio auto-refill).
- `ybcm prev [--json]` — Play previous track.
- `ybcm seek <seconds|+N|-N> [--json]` — Seek to absolute seconds or relative offset (e.g. `+15`, `-10`, `60`).
- `ybcm volume [0-150|+N|-N] [--json]` — Get or set volume (absolute or relative, e.g. `80`, `+10`, `-10`).
- `ybcm status [--json]` — Show state, current track, position/duration, volume, play mode, radio state, queue length.

### Candidate Queue (播放候选列表)
- `ybcm add <query|url|bvid> [--source yt|bili] [--next] [--json]`
- `ybcm add --from-search <N[,M,...]> [--next] [--json]`
- `ybcm queue [list] [--json]` — Show all queued tracks and highlight current index.
- `ybcm queue remove <N> [--json]` — Remove 1-based track `N` from queue.
- `ybcm queue move <from> <to> [--json]` — Move track from 1-based position `from` to `to`.
- `ybcm queue clear [--json]` — Clear the entire queue and stop playback.

### Play Modes & Radio
- `ybcm mode [sequential|loop|single|shuffle] [--json]`
  - `sequential`: Play in order, stop at end (unless radio is active).
  - `loop`: Repeat the entire queue.
  - `single`: Repeat the current track.
  - `shuffle`: Play tracks in the queue in random non-repeating order.
- `ybcm radio [start] [query] [--source yt|bili|all] [--json]`
  Enable random radio mode: fetches matching tracks (or random music seeds if omitted), shuffles them, starts playing, and automatically refills the queue before it runs dry.
- `ybcm radio stop [--json]` — Disable radio auto-refill.
- `ybcm radio status [--json]` — Check radio status.

### Daemon & Meta
- `ybcm daemon [status|start|stop] [--json]` — Inspect or stop the background daemon and `mpv`.
- `ybcm guide` / `ybcm --guide` — Print this built-in AI Agent skill guide.

## JSON Response Contract
All commands with `--json` emit a single JSON object to stdout:
- Success: `{"ok": true, "message": "...", "status": {...}, ...}` (exit code `0`)
- Error: `{"ok": false, "error": "..."}` (exit code `1`)

## Environment Overrides (Isolation & Config)
- `YBCM_CONFIG_DIR`, `YBCM_STATE_DIR`, `YBCM_RUNTIME_DIR`: Override XDG directories (useful for isolated testing).
- `YBCM_MPV_AO`: Override `mpv --ao` audio output driver (e.g. `null` for silent testing).
- Optional config file at `$XDG_CONFIG_HOME/ybcm/config.json`:
  `{"cookies_from_browser": "firefox", "default_source": "all", "default_volume": 80}`
"#;
