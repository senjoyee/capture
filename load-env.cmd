@echo off
REM Loads .env into THIS cmd window. Run from the repo root:
REM   load-env.cmd

for /f "usebackq eol=# tokens=1,* delims==" %%A in (".env") do (
  if not "%%A"=="" (
    set "%%A=%%~B"
  )
)

if defined AZURE_API_KEY (
  echo key loaded
) else (
  echo key still missing — check .env has AZURE_API_KEY=...
)
