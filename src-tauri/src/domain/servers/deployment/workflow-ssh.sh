set -euo pipefail
[[ "$SPIN_HOST" =~ ^[a-zA-Z0-9][a-zA-Z0-9.:-]*$ ]] || { echo 'Invalid SPIN_HOST' >&2; exit 1; }
if ! [[ "$SPIN_PORT" =~ ^[0-9]{1,5}$ ]] || ! (( 10#$SPIN_PORT > 0 && 10#$SPIN_PORT <= 65535 )); then
  echo 'Invalid SPIN_PORT' >&2
  exit 1
fi
[[ "$SPIN_REPOSITORY" =~ ^ghcr\.io/[a-z0-9_.-]+/[a-z0-9_.-]+$ ]] || { echo 'Invalid GHCR repository' >&2; exit 1; }
[[ "$GITHUB_SHA" =~ ^[0-9a-f]{40}$ ]] || { echo 'Invalid commit SHA' >&2; exit 1; }
[[ -n "$SPIN_DEPLOY_KEY" && -n "$SPIN_SSH_KNOWN_HOSTS" ]] || { echo 'Missing deployment channel secrets' >&2; exit 1; }
umask 077
ssh_dir=$(mktemp -d "${RUNNER_TEMP:?}/spin-ssh.XXXXXX")
trap 'rm -rf -- "$ssh_dir"' EXIT
printf '%s\n' "$SPIN_DEPLOY_KEY" > "$ssh_dir/key"
printf '%s\n' "$SPIN_SSH_KNOWN_HOSTS" > "$ssh_dir/known_hosts"
ssh -F /dev/null -T -o BatchMode=yes -o IdentitiesOnly=yes -o IdentityAgent=none \
  -o StrictHostKeyChecking=yes -o "UserKnownHostsFile=$ssh_dir/known_hosts" \
  -o GlobalKnownHostsFile=/dev/null -o ConnectTimeout=30 \
  -o ServerAliveInterval=15 -o ServerAliveCountMax=4 \
  -i "$ssh_dir/key" -p "$SPIN_PORT" -- "deploy@$SPIN_HOST" "$SPIN_REPOSITORY:$GITHUB_SHA"
