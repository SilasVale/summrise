@echo off
rem Shape of the real 9VH run-console.cmd (survey/prep 2026-12-16): cmd variables from set lines,
rem not literal paths, and --data %DIR% where DIR is the console root itself (no data\ subdir).
setlocal
set DIR=C:\SummriseConsole
set EXE=%DIR%\summrise-console.exe
"%EXE%" ^
  --operator-token-file %DIR%\operator.token ^
  --grant-key-file %DIR%\grant.seed ^
  --data %DIR% ^
  --bind 0.0.0.0 ^
  --port 7736 ^
  --trusted-proxy 100.85.163.159 ^
  --access-jwks %DIR%\access-jwks.json ^
  --access-aud 0123456789abcdef0123456789abcdef ^
  --access-issuer https://vale-saisi.cloudflare.access.com
endlocal
