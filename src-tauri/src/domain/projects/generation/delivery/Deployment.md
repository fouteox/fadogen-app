# Releases

Build locally with `podman build -f Containerfile -t web .`. The service listens on port 8080.
Enable Renovate for the repository to keep dependencies, images and actions current.

Push the default branch to publish a Linux amd64 and arm64 image to GHCR.
Use the lowercase repository path and the full commit SHA as the image tag.
Make the package readable by the target before enabling deployment.
Configure the Fadogen site with the same repository, port and a working health path.

Set the repository secrets `FADOGEN_DEPLOY_KEY` and `FADOGEN_SSH_KNOWN_HOSTS`.
Use a dedicated restricted deploy key and verify the host key independently.
Set `FADOGEN_PORT` for a nonstandard SSH port and use a matching known hosts entry.
For a tunneled server, set `FADOGEN_TUNNEL` to `true` and use the SSH hostname.
Set `FADOGEN_HOST` last to enable automatic deployment after publication.

From the default branch, run Deploy to retry the current published revision.
Run Rollback with a trusted previous full commit SHA to reuse its image.
Keep old images available. Rollback leaves data and migrations untouched.
After a security incident, verify registry integrity before reusing a tag.
