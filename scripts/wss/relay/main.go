// Loopback-only TURN test service. Pion owns TURN protocol and authentication.
// A relay may only transfer datagrams to another active allocation in this run.
package main

import (
	"errors"
	"fmt"
	"net"
	"os"
	"os/signal"
	"regexp"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/pion/logging"
	"github.com/pion/turn/v5"
)

const realm = "iris-fixture.invalid"

var loopback = net.IPv4(127, 0, 0, 1)
var denied = errors.New("not an active fixture peer")

type pool struct {
	sync.Mutex
	active      map[int]*relay
	retired     map[int]bool
	allocations atomic.Int64
	forwarded   atomic.Int64
	blocked     atomic.Int64
	late        atomic.Int64
	dropped     atomic.Int64
}

type relay struct {
	net.PacketConn
	pool     *pool
	user     string
	port     int
	impaired bool
}

type generator struct {
	*pool
	impaired bool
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
	r := &relay{PacketConn: conn, pool: p, user: cfg.UserID, port: port, impaired: g.impaired}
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
	if os.Getenv("IRIS_SINGLE_PAIR") == "1" {
		udp, err := net.ListenPacket("udp4", listener.Addr().String())
		if err != nil {
			panic(err)
		}
		packets = []turn.PacketConnConfig{{
			PacketConn:            udp,
			RelayAddressGenerator: generator{pool: p, impaired: true},
			PermissionHandler:     permission,
		}}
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
		AllocationLifetime: 2 * time.Minute,
		PermissionTimeout:  2 * time.Minute,
		ChannelBindTimeout: 2 * time.Minute,
	})
	if err != nil {
		panic(err)
	}
	fmt.Printf("PORT %d\n", listener.Addr().(*net.TCPAddr).Port)
	select {
	case <-stop:
	case <-time.After(3 * time.Minute):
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
