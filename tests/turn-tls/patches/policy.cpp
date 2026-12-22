#include "cohosted_turn.h"
#include <cassert>
#include <iostream>

using namespace minirtc;

int main() {
  assert(UsesNativeIce("desktop"));
  assert(!UsesNativeIce("client-web"));
  const auto ip = CoHostedTurnIp("wss://127.0.0.1:443/ws");
  assert(ip == "127.0.0.1");
  assert(CoHostedTurnIp("wss://[::1]:443/ws") == "::1");
  for (const auto* s : {"https://127.0.0.1:443/ws", "ws://127.0.0.1:443", "127.0.0.1:443",
                        "wss://127.0.0.1:444", "wss://127.0.0.1", "wss://host:443",
                        "wss://user@127.0.0.1:443", "wss://127.0.0.1:443#invalid"})
    assert(CoHostedTurnIp(s).empty());

  IceServerEndpoint e;
  assert(ParseIceServerUrl("turns:127.0.0.1:443?transport=tcp", e));
  e.expires_at = 200;
  e.username = "200:temporary:abcd";
  e.password = "unit-test-only";
  auto allowed = [&](const IceServerEndpoint& server) {
    return CoHostedTurnAllowed(server, ip, "abcd", 100);
  };
  assert(allowed(e));
  assert(!CoHostedTurnAllowed(e, "", "abcd", 100));
  assert(!CoHostedTurnAllowed(e, "127.0.0.2", "abcd", 100));
  assert(!CoHostedTurnAllowed(e, ip, "bcde", 100));
  assert(!CoHostedTurnAllowed(e, ip, "", 100));
  assert(!CoHostedTurnAllowed(e, ip, "abcd", 195));
  assert(!CoHostedTurnAllowed(e, ip, "abcd", -1));
  assert(!CoHostedTurnAllowed(e, ip, "abcd", INT64_MAX));
  auto bad = e; bad.port = 3478; assert(!allowed(bad));
  bad = e; bad.tcp = false; assert(!allowed(bad));
  bad = e; bad.tls = false; assert(!allowed(bad));
  bad = e; bad.turn = false; assert(!allowed(bad));
  bad = e; bad.password.clear(); assert(!allowed(bad));
  bad = e; bad.expires_at = 86501; bad.username = "86501:temporary:abcd"; assert(!allowed(bad));
  for (const auto* name : {"", "anonymous", "200::abcd", "201:temporary:abcd", "200:temporary:abcd2"}) {
    bad = e; bad.username = name; assert(!allowed(bad));
  }
  std::cout << "PASS co-hosted opt-in, address, expiry and ICE credential policy\n";
}
