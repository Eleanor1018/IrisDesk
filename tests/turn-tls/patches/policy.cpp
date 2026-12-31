#include "cohosted_turn.h"
#include <cassert>
#include <iostream>

using namespace minirtc;

int main() {
  assert(UsesNativeIce("desktop"));
  assert(!UsesNativeIce("client-web"));
  const auto ip = CoHostedTurnIp("wss://127.0.0.1:443/ws");
  assert(ip == "127.0.0.1");
  assert(CoHostedTurnIp("wss://127.0.0.1:8443/d/route") == ip);
  assert(CoHostedTurnIp("wss://[::1]:443/ws") == "::1");
  assert(CoHostedTurnIp("wss://[2001:db8::8]:8443/d/route") == "2001:db8::8");
  for (const auto* s : {"https://127.0.0.1:443/ws", "ws://127.0.0.1:443", "127.0.0.1:443",
                        "wss://127.0.0.1:444", "wss://127.0.0.1", "wss://host:443",
                        "wss://user@127.0.0.1:443", "wss://127.0.0.1:443#invalid",
                        "wss://[::1]:5443/path", "wss://[fe80::1%25en0]:443"})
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
  // Only a matching, explicitly issued TCP grant can acquire the TLS alias.
  // It must never displace an existing UDP or TCP fallback.
  for (const std::string host : {"127.0.0.1", "2001:db8::8"}) {
    const auto authority = host.find(':') == std::string::npos ? host : "[" + host + "]";
    IceServerEndpoint tls;
    assert(ParseIceServerUrl("turns:" + authority + ":443?transport=tcp", tls));
    assert(tls.host == host && tls.tls && tls.tcp);
    tls.expires_at = e.expires_at;
    tls.username = e.username;
    tls.password = e.password;
    auto tcp = tls;
    tcp.port = 3478;
    tcp.tls = false;
    auto udp = tcp;
    udp.tcp = false;
    auto check = [&](const IceServerEndpoint& legacy, bool accept, int64_t expiry = 200) {
      IceServerConfiguration config;
      config.servers = {tls, udp, legacy};
      config.id = "abcd";
      config.expires_at = expiry;
      FilterCoHostedTurn(config, host, 100);
      assert(config.servers.size() == (accept ? 3 : 2));
      assert(!config.servers[0].tcp && !config.servers[0].tls);
      assert(!config.servers[1].tls && config.servers[1].port == legacy.port);
      if (accept) assert(config.servers[2].tls && config.servers[2].host == host);
    };
    check(tcp, true);
    check(udp, false);
    check(tcp, false, 201);
    bad = tcp; bad.host = "192.0.2.10"; check(bad, false);
    bad = tcp; bad.port = 3479; check(bad, false);
    bad = tcp; bad.password = "other"; check(bad, false);
    bad = tcp; bad.username = "200:different:abcd"; check(bad, false);
    bad = tcp; bad.expires_at++; check(bad, false);
  }
  std::cout << "PASS co-hosted opt-in, address, expiry and ICE credential policy\n";
}
