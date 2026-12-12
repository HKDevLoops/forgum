Name:           forgum
Version:        0.0.16
Release:        1%{?dist}
Summary:        Cross-platform ANSI animation mascot and shell integration engine

License:        MIT
URL:            https://github.com/HKDevLoops/Forgum
Source0:        %{name}-%{version}.tar.gz

%description
Forgum is a modern terminal mascot and animation engine rendering cowsay, fortune,
and lolcat with physical ANSI effects, procedural biomes, and split-shell integration.

%install
mkdir -p %{buildroot}%{_bindir}
# rpm 6 runs %%install inside BUILD/%%{name}-%%{version}-build (%%mkbuilddir),
# so reference the staged binary in SOURCES explicitly instead of a
# relative path in the build subdirectory.
install -m 755 %{_sourcedir}/forgum %{buildroot}%{_bindir}/forgum

%files
%{_bindir}/forgum

%changelog
* Sat Dec 12 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.16-1
- Release 0.0.16 beta: round-4 security hardening (installer containment and fail-closed checksum verification, fail-closed IPC peer verification with bounded Windows reads, pack metadata sanitization, daemon cleanup traversal guard, clamped IPC speed, TUI editor allowlist/config-path confinement, hook-generator escaping), zero-frame startup race fix scoped by process_shares_terminal, serde_json 1.0.157 security bump and chrono replaced by jiff
* Sat Oct 31 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.15-1
- Release 0.0.15 beta: High-precision nanosecond/millisecond pixel animation engine, Xiaolin Wu subpixel rasterization, zero forced glyph scenery, complete Rust dependency ecosystem upgrade (rand 0.10, sysinfo 0.40, ratatui 0.30, crossterm 0.29, windows-sys 0.61, thiserror 2, criterion 0.8), and comprehensive adversarial security hardening
* Wed Oct 21 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.14-1
- Release 0.0.14 beta: Kali Linux security audit remediation, PID verification guard, IPC bounded buffer protection, VT100 ANSI state machine escaping, thread-safe signal handler, and binary symbol stripping
* Wed Oct 21 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.13-1
- Release 0.0.13 beta: Systematic code audit remediations, CLI completions stdout piping isolation, CWE-78 sanitized telemetry, UTF-8 boundary safe truncation, in-memory PATH scanning, and atomic config persistence
* Sun Oct 18 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.12-1
- Release 0.0.12 beta: Authoritative continuous timeline, zero-allocation triple-buffered recycling pool, sub-cell rasterization (braille/half-block), and VIS-001..VIS-006 forensic fixes
* Sun Oct 18 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.11-1
- Release 0.0.11 beta: 2D alignment test oracle, crash-safe emergency VT restore, bounded log rotation, OKLab perceptual lightness, and sysexits.h codes
* Sat Oct 17 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.10-1
- Release 0.0.10 beta: Split-screen editor isolation, 240Hz biomechanical rigging, TUI mouse hit-testing, and invariant stabilization
* Fri Oct 16 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.9-1
- Release 0.0.9 beta: LSP context autocompletion, diagnostic error recovery, unified config API, and liquid motion battles
* Tue Oct 13 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.8-1
- Release 0.0.8 beta: Procedural tree species diversity, seasonal phenology, celestial arcs, and multi-threaded compute
* Mon Oct 12 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.7-1
- Release 0.0.7 beta: Interactive update method selector, zero-alloc render damage pipeline, security overhaul, and packaging parity
* Mon Oct 12 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.6-1
- Release 0.0.6 beta: Certified Pantone Nature palettes, mascot art detailing, and 120/144/240Hz fluid motion engine
* Mon Oct 12 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.5-1
- Release 0.0.5 beta: Universal Unicode engine, NPU compute priority, and dynamic kinematics offload
* Sun Oct 04 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.4-1
- Release 0.0.4 beta: Moonwalk reverse locomotion, universal aspect ratios, and full CLI audit
* Fri Oct 02 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.3-1
- Release 0.0.3 beta: Biological coat polymorphism, 5 shell attach modes, responsive TUI
* Sun Sep 28 2026 harish2222 <harish2222@users.noreply.github.com> - 0.0.2-1
- Release 0.0.2 beta: Unified keyword mandate, sandbox container support, nature biomes, and split shell integration
* Sat Sep 05 2026 harish2222 <harish2222@users.noreply.github.com> - 0.3.0-1
- Responsive tables, procedural scenery, universal options discovery, and dual binary support
* Mon Jun 30 2026 harish2222 <harish2222@users.noreply.github.com> - 0.1.0-1
- Initial RPM package release
