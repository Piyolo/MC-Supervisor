# Security Policy

## Supported versions

| Version | Supported |
| ------- | --------- |
| 1.0.x   | Yes       |
| < 1.0   | No        |

Only the latest 1.0.x release receives fixes.

## Reporting a vulnerability

Please do not report security issues in public GitHub issues.

Use GitHub's private vulnerability reporting:
[**Report a vulnerability**](https://github.com/Piyolo/MC-Supervisor/security/advisories/new)
(repo **Security** tab → **Report a vulnerability**).

Include as much of the following as you can:

- Affected MC-Supervisor version and Windows version
- Steps to reproduce and the impact
- Any relevant logs or proof-of-concept details

## Scope notes

MC-Supervisor is a local Windows desktop application. It runs PaperMC server
JARs and an optional Playit.gg tunnel agent on your machine, verifies
downloaded builds with SHA-256, and has no server-side component or user
accounts. Reports about the companion website
([MC-Supervisor-Website](https://github.com/Piyolo/MC-Supervisor-Website)) are
welcome through the same channel.
