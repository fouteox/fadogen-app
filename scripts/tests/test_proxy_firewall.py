"""Verify the public-proxy marker never widens a tunnel's ingress policy."""
from pathlib import Path
import unittest
from jinja2 import Environment, StrictUndefined
from ansible.plugins.filter.core import to_bool

ROOT = Path(__file__).resolve().parents[2]
TEMPLATE = ROOT / 'src-tauri/ansible/roles/firewall/templates/fadogen.nft.j2'


class FirewallTest(unittest.TestCase):
    def render(self, tunnel, prepared):
        environment = Environment(undefined=StrictUndefined)
        environment.filters['bool'] = to_bool
        return environment.from_string(TEMPLATE.read_text()).render(
            has_cloudflare_tunnel=tunnel,
            security_ssh_port=2222,
            firewall_public_proxy={'stat': {'exists': prepared}},
        )

    def test_unprepared_server_keeps_only_ssh(self):
        text = self.render(False, False)
        self.assertIn('tcp dport 2222 accept', text)
        self.assertNotIn('tcp dport { 80, 443 }', text)

    def test_prepared_server_retains_ssh_and_public_proxy_ports(self):
        text = self.render(False, True)
        self.assertIn('tcp dport 2222 accept', text)
        self.assertIn('tcp dport { 80, 443 } accept', text)
        self.assertIn('udp dport 443 accept', text)
        self.assertIn('ct state established,related accept', text)
        self.assertNotIn('flush ruleset', text)

    def test_tunnel_never_opens_ingress_even_with_public_marker(self):
        for prepared in (False, True):
            text = self.render(True, prepared)
            self.assertNotIn('tcp dport', text)
            self.assertNotIn('udp dport', text)
            self.assertIn('iif "lo" accept', text)


if __name__ == '__main__':
    unittest.main()
