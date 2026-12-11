# Changelog

All notable changes to zerohead are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Signed release notes (`notes.json` and `notes.json.signed`) shown before and after updating across the web app, TUI, and CLI.
- Automatic fallback model chains for subscription usage limits, sign-outs, and transient overload errors.
- Personal Assistants: ongoing 1-on-1 chat threads for independent agents in the web app and TUI.
- Local model and tier discovery across connected agent tools and OpenRouter, plus unified effort levels.

## [0.14.0] - 2026-12-11

### Added
- Owner Inbox with `flag_for_owner` and employee `report_up` workflows, live unread counts, and answer propagation.
- Routine notification modes (`each_time`, `only_when_needed`, `never`).

## [0.13.0] - 2026-12-10

### Added
- Composio CLI sign-in and direct tool execution without requiring a project key.
- Live push status notifications per company.

### Fixed
- Kept the sidebar agents list from scrolling unnecessarily when a working agent ring pulses.

## [0.12.0] - 2026-12-10

### Added
- Manager pause and resume controls (`agent_pause`, `agent_resume`) and optional immediate agent deletion (`agents_delete_without_approval`).

## [0.11.0] - 2026-12-10

### Added
- Direct Composio account import across user IDs, full toolkit and tool paging, and optional outside tool call approvals.
- Company-wide default connector access (`agents_use_all_connectors`) and full agent settings on `hire_agent` and `agent_update`.

### Changed
- Removed hiring caps.

### Fixed
- Clearer blocked ask handling and browser tab working indicator updates.

## [0.10.1] - 2026-12-09

### Fixed
- Sidebar scroll behavior and minor UI alignment polish.
