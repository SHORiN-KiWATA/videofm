pub const AGENT_GUIDE: &str = r#"# ybcm — AI Agent Music Player Guide (Built-in Skill)

`ybcm` is a fast, headless CLI music player designed for AI Agents. It streams pure audio directly in real time (zero disk audio downloads, RAM-only ring buffer) from **YouTube** and **Bilibili** via a lightweight on-demand background daemon + `mpv`.

## Quick Rules for AI Agents
- Always pass `--json` when you need structured output to parse track IDs, queue indices, or playback status.
- Queue indices and search result indices are **1-based** (`1` = first item).
- The background daemon starts automatically on the first playback/queue command; you do not need to start it manually.
- Bilibili tracks resolve natively via DASH `playurl` for sub-second startup; the next track in the queue is pre-resolved in the background.
- If the user has `ybcm-gui` (or `ybcm ui`) open, every CLI action immediately updates the Vinyl Record-Radio GUI in real time.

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
- `ybcm pause [--json]` / `ybcm resume [--json]` / `ybcm toggle [--json]` / `ybcm stop [--json]`
- `ybcm next [--json]` / `ybcm prev [--json]`
- `ybcm seek <seconds|+N|-N> [--json]`
- `ybcm volume [0-150|+N|-N] [--json]`
- `ybcm status [--json]`

### Candidate Queue (播放候选列表)
- `ybcm add <query|url|bvid> [--source yt|bili] [--next] [--json]`
- `ybcm add --from-search <N[,M,...]> [--next] [--json]`
- `ybcm queue [list] [--json]`
- `ybcm queue remove <N> [--json]`
- `ybcm queue move <from> <to> [--json]`
- `ybcm queue clear [--json]`

### Play Modes & Radio
- `ybcm mode [sequential|loop|single|shuffle] [--json]`
- `ybcm radio [start] [query] [--source yt|bili|all] [--json]`
- `ybcm radio stop [--json]` / `ybcm radio status [--json]`

### GUI, Daemon & Meta
- `ybcm ui` / `ybcm gui` — Launch the Vinyl Record-Radio Wayland GUI (`ybcm-gui`) to watch AI actions live.
- `ybcm daemon [status|start|stop] [--json]` — Inspect or stop the background daemon and `mpv`.
- `ybcm guide` / `ybcm --guide` — Print this built-in AI Agent skill guide.

## JSON Response Contract
- Success: `{"ok": true, "message": "...", "status": {...}, ...}` (exit code `0`)
- Error: `{"ok": false, "error": "..."}` (exit code `1`)

## Environment Overrides (Isolation & Config)
- `YBCM_CONFIG_DIR`, `YBCM_STATE_DIR`, `YBCM_RUNTIME_DIR`, `YBCM_CACHE_DIR`: Override XDG directories.
- `YBCM_MPV_AO`: Override `mpv --ao` audio output driver (e.g. `null` for silent testing).
- Optional config file at `$XDG_CONFIG_HOME/ybcm/config.json`:
  `{"cookies_from_browser": "firefox", "default_source": "all", "default_volume": 80}`
"#;
