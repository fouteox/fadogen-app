# Windows PHP Path Management Options

## Problem

On Windows, NTFS symlinks require either:
- Administrator privileges, OR
- Developer Mode enabled (uncommon for average users)

Goal: Make `php` work in terminal + external programs (Composer, PHPUnit, etc.)

---

## Option 1: Shims (Recommended) ⭐

**Concept**: `.cmd` files that redirect to the correct executable.

```cmd
@echo off
"%LOCALAPPDATA%\Spin\binaries\php84\php.exe" %*
```

**Pros**:
- ✅ No admin privileges required
- ✅ Works with all external programs
- ✅ Industry standard (Scoop, Chocolatey, winget, nvm-windows)
- ✅ Dynamically updatable (rewrite file on version change)

**Cons**:
- ⚠️ Slight startup overhead (~5ms)
- ⚠️ Must rewrite shim on each version change

**Structure**:
```
%LOCALAPPDATA%\Spin\
├── shims\                    # Add to PATH
│   ├── php.cmd              # → php84\php.exe
│   ├── php-cgi.cmd          # → php84\php-cgi.exe
│   └── composer.cmd         # → composer.phar with correct PHP
├── binaries\
│   ├── php84\
│   │   ├── php.exe
│   │   ├── php-cgi.exe
│   │   └── ext\*.dll
│   └── php83\
```

---

## Option 2: PATH Manipulation

**Concept**: Modify PATH to put active version's folder first.

```
PATH = C:\...\Spin\binaries\php84;%PATH%
```

**Pros**:
- ✅ No intermediate files
- ✅ Native performance

**Cons**:
- ❌ Requires terminal restart after version change
- ❌ System PATH modification = admin privileges
- ❌ User PATH only = existing sessions not updated
- ❌ Conflicts if another PHP in PATH

---

## Option 3: Symlinks with Optional Elevation

**Concept**: Request admin if available, fallback to shims.

**Pros**:
- ✅ Native symlinks if possible (optimal perf)
- ✅ Robust fallback

**Cons**:
- ⚠️ Complex UX (UAC popup)
- ⚠️ Double code to maintain

---

## Option 4: App Execution Alias (Windows 10+)

**Concept**: Use Windows Store app execution aliases.

**Cons**:
- ❌ Reserved for MSIX/AppX apps
- ❌ Not applicable here

---

## Option 5: Junction Points

**Concept**: Use NTFS junctions (directory hard links).

```
%LOCALAPPDATA%\Spin\current\ → %LOCALAPPDATA%\Spin\binaries\php84\
```

**Pros**:
- ✅ No admin privileges for directories
- ✅ Transparent to applications

**Cons**:
- ❌ Only works for directories, not individual files
- ❌ Must add `current\` to PATH (same issues as Option 2)
- ⚠️ Recreation requires removing existing junction first

---

## Option 6: Batch Wrapper with Config File

**Concept**: Single permanent shim that reads version from config file.

```cmd
@echo off
for /f "tokens=*" %%v in (%LOCALAPPDATA%\Spin\default_php) do set PHP_VERSION=%%v
"%LOCALAPPDATA%\Spin\binaries\%PHP_VERSION%\php.exe" %*
```

**Pros**:
- ✅ Never need to rewrite shim
- ✅ Version stored in simple text file

**Cons**:
- ⚠️ Slightly more complex shim logic
- ⚠️ File read on every invocation

---

## Recommendation

**Option 1 (Shims)** is the most robust and widely-adopted solution:

1. **Automatic PATH setup**: Add `shims\` folder to user PATH via registry at first launch
2. **Automatic shim update**: Rewrite `.cmd` files when default PHP version changes
3. **Zero admin privileges**: Uses `HKCU\Environment\Path` (user-level, no UAC)

This matches the approach used by:
- Scoop package manager
- nvm-windows
- Chocolatey
- pyenv-win
- rustup
