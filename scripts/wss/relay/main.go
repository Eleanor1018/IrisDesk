// Loopback-only TURN test service. Pion owns TURN protocol and authentication.
// A relay may only transfer datagrams to another active allocation in this run.
package main

import (
	"bytes"
	"errors"
	"fmt"
	"net"
	"os"
	"os/signal"
	"regexp"
	"strconv"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/pion/logging"
	"github.com/pion/stun/v4"
	"github.com/pion/turn/v5"
)

const realm = "iris-fixture.invalid"

var loopback = net.IPv4(127, 0, 0, 1)
var denied = errors.New("not an active fixture peer")

// Pion has already committed the allocation. Hold only UDP Allocate success
// responses, including retransmissions. Authentication and Refresh stay live.
type delayedUDP struct {
	net.PacketConn
	later         func(func())
	pending       sync.Map // client address -> still awaiting its first response
	delayed       atomic.Int64
	releasedEarly atomic.Int64
}

func (c *delayedUDP) WriteTo(data []byte, addr net.Addr) (int, error) {
	msg := stun.Message{Raw: data}
	if stun.IsMessage(data) && msg.Decode() == nil && msg.Type.Class == stun.ClassSuccessResponse {
		key := addr.String()
		switch msg.Type.Method {
		case stun.MethodAllocate:
			// Bound queued callbacks even if a broken client retransmits forever.
			if c.delayed.Add(1) > 128 {
				return 0, errors.New("too many delayed Allocate responses")
			}
			c.pending.LoadOrStore(key, true)
			reply := bytes.Clone(data)
			c.later(func() {
				c.pending.CompareAndSwap(key, true, false)
				_, _ = c.PacketConn.WriteTo(reply, addr)
			})
			return len(data), nil
		case stun.MethodRefresh:
			lifetime, _ := msg.Get(stun.AttrLifetime)
			if bytes.Equal(lifetime, []byte{0, 0, 0, 0}) {
				if waiting, _ := c.pending.LoadAndDelete(key); waiting == true {
					c.releasedEarly.Add(1)
				}
			}
		}
	}
	return c.PacketConn.WriteTo(data, addr)
}

type pool struct {
	sync.Mutex
	active         map[int]*relay
	retired        map[int]bool
	allocations    atomic.Int64
	udpAllocations int
	forwarded      atomic.Int64
	blocked        atomic.Int64
	late           atomic.Int64
	dropped        atomic.Int64
}

type relay struct {
	net.PacketConn
	pool     *pool
	user     string
	port     int
	viaUDP   bool
	impaired bool
}

type generator struct {
	*pool
	viaUDP   bool
	impaired bool
}

// Distinguish the client transport, not the peer-facing sockets (all UDP).
// A TCP disconnect can release a lease even without an explicit Refresh(0).
func (p *pool) remaining() (udp, tcp, udpTotal int) {
	p.Lock()
	defer p.Unlock()
	for _, r := range p.active {
		if r.viaUDP {
			udp++
		} else {
			tcp++
		}
	}
	return udp, tcp, p.udpAllocations
}

func (p *pool) Validate() error { return nil }

// Never open a TCP peer listener or dial out, even for RFC 6062 requests.
func (p *pool) AllocateListener(turn.AllocateListenerConfig) (net.Listener, net.Addr, error) {
	return nil, nil, denied
}

func (p *pool) AllocateConn(turn.AllocateConnConfig) (net.Conn, error) {
	return nil, denied
}

func (g generator) AllocatePacketConn(cfg turn.AllocateListenerConfig) (net.PacketConn, net.Addr, error) {
	p := g.pool
	p.Lock()
	defer p.Unlock()
	if cfg.Network != "udp4" || cfg.RequestedPort != 0 || cfg.UserID == "" || len(p.active) >= 8 {
		return nil, nil, denied
	}
	conn, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		return nil, nil, err
	}
	port := conn.LocalAddr().(*net.UDPAddr).Port
	r := &relay{PacketConn: conn, pool: p, user: cfg.UserID, port: port, viaUDP: g.viaUDP, impaired: g.impaired}
	if g.viaUDP {
		p.udpAllocations++
	}
	delete(p.retired, port)
	p.active[port] = r
	p.allocations.Add(1)
	return r, conn.LocalAddr(), nil
}

func (r *relay) permittedLocked(address net.Addr) bool {
	addr, ok := address.(*net.UDPAddr)
	if !ok || !addr.IP.Equal(loopback) || addr.Zone != "" || r.pool.active[r.port] != r {
		return false
	}
	other := r.pool.active[addr.Port]
	return other != nil && other.user != r.user
}

func (r *relay) WriteTo(data []byte, dest net.Addr) (int, error) {
	// Hold the lock through the send so the destination cannot be unbound
	// and replaced by an unrelated local service between check and send.
	r.pool.Lock()
	defer r.pool.Unlock()
	if !r.permittedLocked(dest) {
		r.pool.blocked.Add(1)
		// Identify packets racing a peer's teardown without relaxing isolation.
		if addr, ok := dest.(*net.UDPAddr); ok && addr.IP.Equal(loopback) &&
			addr.Zone == "" && r.pool.retired[addr.Port] {
			r.pool.late.Add(1)
		}
		return 0, denied
	}
	// In the one-pair scenario UDP allocations work, but the path
	// between relays drops packets unless both clients chose TURN/TCP.
	if r.impaired || r.pool.active[dest.(*net.UDPAddr).Port].impaired {
		r.pool.dropped.Add(1)
		return len(data), nil
	}
	n, err := r.PacketConn.WriteTo(data, dest)
	if err == nil {
		r.pool.forwarded.Add(1)
	}
	return n, err
}

func (r *relay) ReadFrom(data []byte) (int, net.Addr, error) {
	for {
		n, src, err := r.PacketConn.ReadFrom(data)
		if err != nil {
			return 0, nil, err
		}
		r.pool.Lock()
		allowed := r.permittedLocked(src)
		r.pool.Unlock()
		if allowed {
			return n, src, nil
		}
	}
}

func (r *relay) Close() error {
	r.pool.Lock()
	defer r.pool.Unlock()
	if r.pool.active[r.port] == r {
		delete(r.pool.active, r.port)
		if r.pool.retired == nil {
			r.pool.retired = make(map[int]bool)
		}
		r.pool.retired[r.port] = true
	}
	return r.PacketConn.Close()
}

func main() {
	secret := os.Getenv("COTURN_AUTH_SECRET")
	if len(secret) != 64 {
		panic("expect a fresh per-run secret")
	}
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGTERM, os.Interrupt)
	listener, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		panic(err)
	}
	p := &pool{active: make(map[int]*relay)}
	logs := logging.NewDefaultLoggerFactory()
	logs.DefaultLogLevel = logging.LogLevelDisabled
	authenticate := turn.LongTermTURNRESTAuthHandler(secret, logs.NewLogger("rest"))
	usernames := regexp.MustCompile("^[0-9]{10}:(cli-)?[0-9]{9}:[0-9a-f]{32}$")
	permission := func(_ net.Addr, ip net.IP) bool { return ip.Equal(loopback) }
	var packets []turn.PacketConnConfig
	var delayed *delayedUDP
	singlePair := os.Getenv("IRIS_SINGLE_PAIR") == "1"
	if singlePair || os.Getenv("IRIS_TURN_UDP") == "1" {
		udp, err := net.ListenPacket("udp4", listener.Addr().String())
		if err != nil {
			panic(err)
		}
		if raw := os.Getenv("IRIS_ALLOCATE_DELAY_MS"); raw != "" {
			ms, err := strconv.Atoi(raw)
			if err != nil || ms < 1 || ms > 5000 {
				panic("invalid Allocate delay")
			}
			delayed = &delayedUDP{PacketConn: udp, later: func(f func()) {
				time.AfterFunc(time.Duration(ms)*time.Millisecond, f)
			}}
			udp = delayed
		}
		packets = []turn.PacketConnConfig{{
			PacketConn:            udp,
			RelayAddressGenerator: generator{pool: p, viaUDP: true, impaired: singlePair},
			PermissionHandler:     permission,
		}}
	}
	lifetime := 2 * time.Minute
	if os.Getenv("IRIS_SLOW_APPROVAL") == "1" {
		// A deliberate 183s approval cannot use the normal 120s relay.
		lifetime = 5 * time.Minute
	}
	server, err := turn.NewServer(turn.ServerConfig{
		PacketConnConfigs: packets,
		Realm:             realm,
		LoggerFactory:     logs,
		AuthHandler: func(ra *turn.RequestAttributes) (string, []byte, bool) {
			if ra.Realm != realm || !usernames.MatchString(ra.Username) {
				return "", nil, false
			}
			return authenticate(ra)
		},
		ListenerConfigs: []turn.ListenerConfig{{
			Listener:              listener,
			RelayAddressGenerator: generator{pool: p},
			PermissionHandler:     permission,
		}},
		AllocationLifetime: lifetime,
		PermissionTimeout:  lifetime,
		ChannelBindTimeout: lifetime,
	})
	if err != nil {
		panic(err)
	}
	fmt.Printf("PORT %d\n", listener.Addr().(*net.TCPAddr).Port)
	select {
	case <-stop:
	case <-time.After(lifetime + time.Minute):
	}
	// Never credit Server.Close with client cleanup. Let in-flight deallocations
	// drain briefly, well below the allocation lifetime.
	until := time.Now().Add(1500 * time.Millisecond)
	checkRelease := os.Getenv("IRIS_CHECK_RELEASE") == "1"
	for {
		active := server.AllocationCount()
		udp, tcp, total := p.remaining()
		if !checkRelease || (active == 0 && udp == 0 && tcp == 0) || !time.Now().Before(until) {
			fmt.Printf("Before close active=%d udp_active=%d tcp_active=%d udp_allocations=%d\n",
				active, udp, tcp, total)
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	if delayed != nil {
		fmt.Printf("UDP allocate_delayed=%d released_before_reply=%d\n",
			delayed.delayed.Load(), delayed.releasedEarly.Load())
	}
	_ = server.Close()
	name := "TURN/TCP"
	if len(packets) > 0 {
		name = "TURN/TCP+UDP"
	}
	fmt.Printf("%s allocations=%d forwarded=%d blocked=%d late=%d", name,
		p.allocations.Load(), p.forwarded.Load(), p.blocked.Load(), p.late.Load())
	if len(packets) > 0 {
		fmt.Printf(" dropped=%d", p.dropped.Load())
	}
	fmt.Println()
}
