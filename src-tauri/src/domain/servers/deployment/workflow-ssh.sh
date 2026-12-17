set -euo pipefail
[[ "$FADOGEN_HOST" =~ ^[a-zA-Z0-9][a-zA-Z0-9.:-]*$ ]] || { echo 'Invalid FADOGEN_HOST' >&2; exit 1; }
if ! [[ "$FADOGEN_PORT" =~ ^[0-9]{1,5}$ ]] || ! (( 10#$FADOGEN_PORT > 0 && 10#$FADOGEN_PORT <= 65535 )); then
  echo 'Invalid FADOGEN_PORT' >&2
  exit 1
fi
[[ "$FADOGEN_REPOSITORY" =~ ^ghcr\.io/[a-z0-9_.-]+/[a-z0-9_.-]+$ ]] || { echo 'Invalid GHCR repository' >&2; exit 1; }
[[ "$GITHUB_SHA" =~ ^[0-9a-f]{40}$ ]] || { echo 'Invalid commit SHA' >&2; exit 1; }
[[ "$FADOGEN_TUNNEL" == true || "$FADOGEN_TUNNEL" == false ]] || { echo 'Invalid FADOGEN_TUNNEL' >&2; exit 1; }
[[ -n "$FADOGEN_DEPLOY_KEY" && -n "$FADOGEN_SSH_KNOWN_HOSTS" ]] || { echo 'Missing deployment channel secrets' >&2; exit 1; }
umask 077
ssh_dir=$(mktemp -d "${RUNNER_TEMP:?}/fadogen-ssh.XXXXXX")
trap 'rm -rf -- "$ssh_dir"' EXIT
printf '%s\n' "$FADOGEN_DEPLOY_KEY" > "$ssh_dir/key"
printf '%s\n' "$FADOGEN_SSH_KNOWN_HOSTS" > "$ssh_dir/known_hosts"
proxy=()
if [[ "$FADOGEN_TUNNEL" == true ]]; then
  curl -fsSL --retry 3 -o "$ssh_dir/cloudflared" \
    https://github.com/cloudflare/cloudflared/releases/download/2026.9.1/cloudflared-linux-amd64
  printf '%s  %s\n' 03f1f25d1cc93b9ad6c60569d44060bc4f17ed97075760ed8cfca4b12dcd68cc "$ssh_dir/cloudflared" | sha256sum --check --quiet
  chmod 700 "$ssh_dir/cloudflared"
  proxy=(-o "ProxyCommand=$ssh_dir/cloudflared access ssh --hostname %h")
fi
ssh -F /dev/null -T -o BatchMode=yes -o IdentitiesOnly=yes -o IdentityAgent=none \
  -o StrictHostKeyChecking=yes -o "UserKnownHostsFile=$ssh_dir/known_hosts" \
  -o GlobalKnownHostsFile=/dev/null -o ConnectTimeout=30 \
  -o ServerAliveInterval=15 -o ServerAliveCountMax=4 ${proxy[@]+"${proxy[@]}"} \
  -i "$ssh_dir/key" -p "$FADOGEN_PORT" -- "deploy@$FADOGEN_HOST" "$FADOGEN_REPOSITORY:$GITHUB_SHA"
