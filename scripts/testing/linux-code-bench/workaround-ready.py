# VM-local workaround of the bench for issue #204, applied to the VM's copy of
# the tree and never to the repository: gives the database
# server of the member five seconds to answer before the copy saves it.
import os
p = os.path.expanduser('~/fadogen/src-tauri/src/domain/services/mode/manager.rs')
s = open(p).read()
old = '''                    Ok(()) => {
                        if let Err(e) = data_copy::copy_into_member('''
new = '''                    Ok(()) => {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        if let Err(e) = data_copy::copy_into_member('''
assert s.count(old) == 1
open(p, 'w').write(s.replace(old, new))
print('workaround applied')
