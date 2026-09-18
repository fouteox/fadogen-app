# VM-local workaround of the bench for issue #203, applied to the VM's copy of
# the tree and never to the repository: waits for the database
# member to leave `activating` before its activity is judged.
import os
p = os.path.expanduser('~/fadogen/src-tauri/src/domain/services/mode/database.rs')
s = open(p).read()
old = '''            let output = podman
                .systemctl_user(&["is-active", &format!("fadogen-{}-db.service", pod.slug)])
                .await
                .map_err(|_| failure(pod, "database activity could not be observed"))?;
'''
new = '''            let mut output = podman
                .systemctl_user(&["is-active", &format!("fadogen-{}-db.service", pod.slug)])
                .await
                .map_err(|_| failure(pod, "database activity could not be observed"))?;
            for _ in 0..180 {
                if output.stdout.trim() != "activating" {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                output = podman
                    .systemctl_user(&["is-active", &format!("fadogen-{}-db.service", pod.slug)])
                    .await
                    .map_err(|_| failure(pod, "database activity could not be observed"))?;
            }
'''
assert s.count(old) == 1
open(p, 'w').write(s.replace(old, new))
print('workaround applied')
