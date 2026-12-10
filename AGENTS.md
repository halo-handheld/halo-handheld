# Halo CE Native PSP Port (`halo-psp-port`) — Always-On Parity Rules

1. **Perfect 1:1 Halo CE Parity Is Mandatory:** Read `.agents/skills/halo-ce-parity/SKILL.md` and `.agents/skills/game-porting/SKILL.md` (which documents all cross-layer work required for true Halo CE parity plus every difficulty & proven solution) before making changes to gameplay, cutscenes, HaloScript VM, AI, characters, vehicles, animations, audio, camera, HUD, or asset cooking.
2. **Source-First Verification:** Cross-check EVERY behavior against the decompiled Blam! C engine (`ChupathingyCE` at `<HOME>/Desktop/test-work/sierra-tools/cache/engine-chupa-d98982b8e92c1bf2c96cf9953b9b890b2a421616/source/`) and retail Xbox v5 `.map` tags (`<HOME>/Desktop/halo-psp-plan/extracted-rev2/maps/`).
3. **Zero Shortcuts / Zero Fake Spawns:** Never substitute placeholder models, hardcoded mission spawns (`spawn_a30_vehicles`, etc.), synthetic approximations, or silently stubbed HaloScript opcodes.
4. **Thermal & Build Discipline:** Always compile with `CARGO_BUILD_JOBS=1`, check SoC temperature via `python3 <HOME>/.gemini/antigravity/scratch/check_temp.py`, and pause if `soc_avg >= 56.0°C`.
5. **Visual Proof:** Verify every parity fix with host tests AND live 480×272 PPSSPP screenshots before marking it complete.
6. **Default Mission Porting Plan:** Always follow `MISSION_PORTING_PLAN.md` (Phases 0–6 + 4 Verification Gates) whenever porting a new mission or bringing an existing mission, its gameplay, AI, cutscenes, or HUD to full 1:1 Halo CE parity.
