set -euo pipefail
[[ "$FADOGEN_HOST" =~ ^[a-zA-Z0-9][a-zA-Z0-9.:-]*$ ]] || { echo 'Invalid FADOGEN_HOST' >&2; exit 1; }
if ! [[ "$FADOGEN_PORT" =~ ^[0-9]{1,5}$ ]] || ! (( 10#$FADOGEN_PORT > 0 && 10#$FADOGEN_PORT <= 65535 )); then
  echo 'Invalid FADOGEN_PORT' >&2
  exit 1
fi
[[ "$FADOGEN_REPOSITORY" =~ ^ghcr\.io/[a-z0-9_.-]+/[a-z0-9_.-]+$ ]] || { echo 'Invalid GHCR repository' >&2; exit 1; }
[[ "$GITHUB_SHA" =~ ^[0-9a-f]{40}$ ]] || { echo 'Invalid commit SHA' >&2; exit 1; }
[[ "$FADOGEN_TUNNEL" == true || "$FADOGEN_TUNNEL" == false ]] || { echo 'Invalid FADOGEN_TUNNEL' >&2; exit 1; }
# A preview environment's key takes the pull request's number first, and
# removes that pull request's preview in place of an image.
command="$FADOGEN_REPOSITORY:$GITHUB_SHA"
if [[ -n "${FADOGEN_PREVIEW:-}" ]]; then
  [[ "$FADOGEN_PREVIEW" =~ ^[1-9][0-9]{0,5}$ ]] || { echo 'Invalid FADOGEN_PREVIEW' >&2; exit 1; }
  case "${FADOGEN_PREVIEW_ACTION:-}" in
    deploy) command="$FADOGEN_PREVIEW $command" ;;
    remove) command="$FADOGEN_PREVIEW remove" ;;
    *) echo 'Invalid FADOGEN_PREVIEW_ACTION' >&2; exit 1 ;;
  esac
fi
[[ -n "$FADOGEN_DEPLOY_KEY" && -n "$FADOGEN_SSH_KNOWN_HOSTS" ]] || { echo 'Missing deployment channel secrets' >&2; exit 1; }
umask 077
ssh_dir=$(mktemp -d "${RUNNER_TEMP:?}/fadogen-ssh.XXXXXX")
trap 'rm -rf -- "$ssh_dir"' EXIT
printf '%s\n' "$FADOGEN_DEPLOY_KEY" > "$ssh_dir/key"
printf '%s\n' "$FADOGEN_SSH_KNOWN_HOSTS" > "$ssh_dir/known_hosts"
proxy=()
if [[ "$FADOGEN_TUNNEL" == true ]]; then
  curl -fsSL --retry 3 -o "$ssh_dir/cloudflared" \
    https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-linux-amd64
  printf '%s  %s\n' 758796d8fdea3c095a6899865e50a7a80b99d12d63a6e0e881ac14dcb1da51c2 "$ssh_dir/cloudflared" | sha256sum --check --quiet
  chmod 700 "$ssh_dir/cloudflared"
  proxy=(-o "ProxyCommand=$ssh_dir/cloudflared access ssh --hostname %h")
fi
ssh -F /dev/null -T -o BatchMode=yes -o IdentitiesOnly=yes -o IdentityAgent=none \
  -o StrictHostKeyChecking=yes -o "UserKnownHostsFile=$ssh_dir/known_hosts" \
  -o GlobalKnownHostsFile=/dev/null -o ConnectTimeout=30 \
  -o ServerAliveInterval=15 -o ServerAliveCountMax=4 ${proxy[@]+"${proxy[@]}"} \
  -i "$ssh_dir/key" -p "$FADOGEN_PORT" -- "deploy@$FADOGEN_HOST" "$command"
