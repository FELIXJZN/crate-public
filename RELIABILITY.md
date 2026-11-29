✅ Copilot reliability branch for Windows 10/11 low-end PCs

## Included changes
- Low-power mode automatically enabled for 4 threads or less.
- Frontend reduced-motion, responsive layout, and lightweight fallback CSS.
- App startup and rescan workload staggered and bounded.
- Audio waveforms and stem loading limited on low-end PCs.
- Project capture retries add bounded backoff and avoid blocking startup.

## Verification
- Requires Windows/WebView2 testing; no physical Windows environment is available in this session.
