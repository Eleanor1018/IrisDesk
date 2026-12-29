// Point PKG_CONFIG_PATH at the patched desktop libnice built by MiniRTC.
// c++ -std=c++17 native/test_ice_dual_stack.cc $(pkg-config --cflags --libs nice) -o test_ice
#ifdef NDEBUG
#undef NDEBUG
#endif

#include <nice.h>

#include <cassert>
#include <initializer_list>

namespace {
constexpr auto v4 = G_SOCKET_FAMILY_IPV4;
constexpr auto v6 = G_SOCKET_FAMILY_IPV6;

NiceAddress loopback(GSocketFamily family) {
  NiceAddress addr{};
  assert(nice_address_set_from_string(&addr, family == v4 ? "127.0.0.1" : "::1"));
  return addr;
}

// Listen on independent local ports so we can observe the order of real STUN
// Binding requests. Never answer, so that nomination cannot end the race.
struct Probe {
  GSocket* socket;
  NiceCandidate* candidate;

  Probe(GSocketFamily family, guint id,
        NiceCandidateType type = NICE_CANDIDATE_TYPE_HOST)
      : socket(g_socket_new(family, G_SOCKET_TYPE_DATAGRAM, G_SOCKET_PROTOCOL_UDP, nullptr)),
        candidate(nice_candidate_new(type)) {
    assert(socket);
    auto* ip = g_inet_address_new_loopback(family);
    auto* binding = g_inet_socket_address_new(ip, 0);
    assert(g_socket_bind(socket, binding, FALSE, nullptr));
    auto* bound = g_socket_get_local_address(socket, nullptr);
    candidate->addr = loopback(family);
    nice_address_set_port(&candidate->addr,
                          g_inet_socket_address_get_port(G_INET_SOCKET_ADDRESS(bound)));
    candidate->base_addr = candidate->addr;
    candidate->transport = NICE_CANDIDATE_TRANSPORT_UDP;
    candidate->stream_id = candidate->component_id = 1;
    candidate->priority = 2000000000 - id * 10000000;
    g_snprintf(candidate->foundation, sizeof(candidate->foundation), "%u", id);
    g_object_unref(bound);
    g_object_unref(binding);
    g_object_unref(ip);
  }

  Probe(const Probe&) = delete;
  Probe& operator=(const Probe&) = delete;

  ~Probe() {
    nice_candidate_free(candidate);
    g_object_unref(socket);
  }
};

void trickle(NiceAgent* agent, std::initializer_list<Probe*> probes) {
  GSList* list = nullptr;
  for (auto* p : probes) list = g_slist_append(list, p->candidate);
  assert(nice_agent_set_remote_candidates(agent, 1, 1, list) == static_cast<int>(probes.size()));
  g_slist_free(list);
}

NiceAgent* create_agent() {
  auto options = static_cast<NiceAgentOption>(NICE_AGENT_OPTION_ICE_TRICKLE |
                                              NICE_AGENT_OPTION_REGULAR_NOMINATION);
  auto* agent = nice_agent_new_full(nullptr, NICE_COMPATIBILITY_RFC5245, options);
  g_object_set(agent, "ice-tcp", FALSE, "upnp", FALSE, "stun-pacing-timer", 20u, nullptr);
  assert(nice_agent_add_stream(agent, 1) == 1);
  for (const auto family : {v4, v6}) {
    auto addr = loopback(family);
    assert(nice_agent_add_local_address(agent, &addr));
  }
  assert(nice_agent_gather_candidates(agent, 1));
  assert(nice_agent_set_remote_credentials(agent, 1, "trickle", "local-test-only-credentials"));
  return agent;
}

Probe* next(std::initializer_list<Probe*> probes) {
  const auto deadline = g_get_monotonic_time() + G_TIME_SPAN_SECOND;
  do {
    g_main_context_iteration(nullptr, FALSE);
    for (auto* p : probes) {
      if (!g_socket_condition_check(p->socket, G_IO_IN)) continue;
      char data[1024];
      assert(g_socket_receive(p->socket, data, sizeof(data), nullptr, nullptr) >= 20);
      assert(data[0] == 0 && data[1] == 1);
      return p;
    }
    g_usleep(1000);
  } while (g_get_monotonic_time() < deadline);
  return nullptr;
}

void race(GSocketFamily first, NiceCandidateType alternate, bool late) {
  auto* agent = create_agent();
  Probe a(first, 1), b(first, 2), c(first, 3);
  Probe other(first == v4 ? v6 : v4, 4, alternate);
  const auto probes = {&a, &b, &c, &other};

  if (late) {
    trickle(agent, {&a, &b});
    assert(next(probes) == &a);
    assert(next(probes) == &b);
    // The other family arrives only after two successful sends.
    trickle(agent, {&c, &other});
  } else {
    trickle(agent, {&a, &c, &other});
    assert(next(probes) == &a);
  }
  // Try a direct alternative once, then resume ICE priority order.
  // A relay must never jump ahead just because its family is new.
  const bool relay = alternate == NICE_CANDIDATE_TYPE_RELAYED;
  assert(next(probes) == (relay ? &c : &other));
  assert(next(probes) == (relay ? &other : &c));
  g_object_unref(agent);
}

void three_direct_paths(GSocketFamily first) {
  auto* agent = create_agent();
  Probe a(first, 1), b(first, 2), c(first, 3);
  Probe other(first == v4 ? v6 : v4, 4);
  Probe mapped(v4, 5, NICE_CANDIDATE_TYPE_SERVER_REFLEXIVE);
  const auto probes = {&a, &b, &c, &other, &mapped};
  trickle(agent, probes);

  // Never displace the top ICE pair. Cover both IPv6 and the mapped IPv4
  // address before trying more interfaces, then resume normal priorities.
  assert(next(probes) == &a);
  assert(next(probes) == (first == v4 ? &other : &mapped));
  assert(next(probes) == (first == v4 ? &mapped : &other));
  assert(next(probes) == &b);
  assert(next(probes) == &c);
  g_object_unref(agent);
}

void late_direct_paths() {
  auto* agent = create_agent();
  Probe a(v4, 1), b(v4, 2), c(v4, 3), d(v4, 4);
  Probe ipv6(v6, 5), mapped(v4, 6, NICE_CANDIDATE_TYPE_SERVER_REFLEXIVE);
  const auto probes = {&a, &b, &c, &d, &ipv6, &mapped};
  trickle(agent, {&a, &b, &c, &d});
  assert(next(probes) == &a);
  assert(next(probes) == &b);

  // These new foundations arrive while c and d are already waiting. Do not
  // wait for the higher-priority IPv4 host queue to drain before probing them.
  trickle(agent, {&ipv6, &mapped});
  const auto* one = next(probes);
  const auto* two = next(probes);
  assert((one == &ipv6 && two == &mapped) || (one == &mapped && two == &ipv6));
  assert(next(probes) == &c);
  assert(next(probes) == &d);
  g_object_unref(agent);
}
}  // namespace

int main() {
  for (const auto first : {v4, v6}) {
    for (const bool late : {false, true}) {
      race(first, NICE_CANDIDATE_TYPE_HOST, late);
      race(first, NICE_CANDIDATE_TYPE_SERVER_REFLEXIVE, late);
      race(first, NICE_CANDIDATE_TYPE_RELAYED, late);
    }
  }
  three_direct_paths(v4);
  three_direct_paths(v6);
  late_direct_paths();
}
