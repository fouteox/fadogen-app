"""Verify the SSH access policy of a provisioned server."""
from pathlib import Path
import unittest
from jinja2 import Environment, StrictUndefined
from ansible.plugins.filter.core import to_bool

ROLE = Path(__file__).resolve().parents[2] / 'src-tauri/ansible/roles/sshd'
KEYS_ONLY = ['PasswordAuthentication no', 'KbdInteractiveAuthentication no', 'PermitRootLogin no']


class SshdPolicyTest(unittest.TestCase):
    def settings(self, tunnel):
        environment = Environment(undefined=StrictUndefined)
        environment.filters['bool'] = to_bool
        # The app hands every variable over as a string.
        text = environment.from_string((ROLE / 'templates/00-fadogen.conf.j2').read_text()).render(
            has_cloudflare_tunnel=tunnel)
        return [line for line in text.splitlines() if line and not line.startswith('#')]

    def test_a_directly_reached_server_keeps_the_penalties_of_strangers(self):
        self.assertEqual(self.settings('false'), KEYS_ONLY)

    def test_a_tunneled_server_never_penalizes_the_address_all_its_clients_share(self):
        self.assertEqual(self.settings('true'), [*KEYS_ONLY, 'PerSourcePenalties no'])


if __name__ == '__main__':
    unittest.main()
