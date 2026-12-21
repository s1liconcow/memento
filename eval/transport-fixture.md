# Transport compatibility fixture

Optional tests use the official MCP SDK, Moto on a loopback port and the upstream SQLiteCG fixture. The real snapshot restored 11,461 nodes and 34,963 distinct typed edges from a compressed base and three deltas. It transferred 10,709,690 bytes on cold load and 1,131 bytes on an unchanged refresh. Real AWS credentials are unnecessary.

The following optional check covers compatibility with an existing snapshot. Run after building the Rust release.

```sh
D="$(mktemp -d)"
mkdir -p "$D/sqlitecg"
curl -fLSs https://codeload.github.com/s1liconcow/sqlitecg/tar.gz/d7e7b779f4d0df9329c1d3ac814e193d597d1847 -o "$D/sqlitecg.tar.gz"
tar -xzf "$D/sqlitecg.tar.gz" -C "$D/sqlitecg" --strip-components=1
TEST_SQLITECG="$D/sqlitecg" python3 eval/integration.py
```
