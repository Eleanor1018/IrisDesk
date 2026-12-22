package main

import (
	"bytes"
	"errors"
	"net"
	"testing"

	"github.com/pion/stun/v4"
	"github.com/pion/turn/v5"
)

type recordConn struct {
	net.PacketConn
	sent int
	last []byte
}

func (c *recordConn) WriteTo(data []byte, _ net.Addr) (int, error) {
	c.sent++
	c.last = bytes.Clone(data)
	return len(data), nil
}

func (c *recordConn) Close() error { return nil }

func TestOnlyAllocateSuccessIsDelayed(t *testing.T) {
	conn := &recordConn{}
	var queue []func()
	udp := &delayedUDP{PacketConn: conn, later: func(send func()) {
		queue = append(queue, send)
	}}
	addr := &net.UDPAddr{IP: loopback, Port: 39000}
	send := func(data []byte) {
		t.Helper()
		if n, err := udp.WriteTo(data, addr); err != nil || n != len(data) {
			t.Fatalf("send: n=%d err=%v", n, err)
		}
	}
	send([]byte{1, 2, 3})
	send(stun.MustBuild(stun.NewType(stun.MethodAllocate, stun.ClassErrorResponse)).Raw)
	reply := stun.MustBuild(stun.NewType(stun.MethodAllocate, stun.ClassSuccessResponse)).Raw
	send(reply)
	send(reply)
	if conn.sent != 2 || len(queue) != 2 || udp.delayed.Load() != 2 {
		t.Fatal("delay both success responses but not challenges or data")
	}
	refresh := stun.MustBuild(stun.NewType(stun.MethodRefresh, stun.ClassSuccessResponse))
	refresh.Add(stun.AttrLifetime, []byte{0, 0, 0, 0})
	send(refresh.Raw)
	if conn.sent != 3 || udp.releasedEarly.Load() != 1 {
		t.Fatal("Refresh(0) should finish before either pending reply")
	}
	want := bytes.Clone(reply)
	clear(reply)
	for _, flush := range queue {
		flush()
		if !bytes.Equal(want, conn.last) {
			t.Fatal("delayed response depended on Pion buffer lifetime")
		}
	}
	// Once a first response has left, a delayed retransmission must not
	// turn a normal release into a successful early-close test.
	send(want)
	queue[2]()
	send(want)
	send(refresh.Raw)
	if udp.releasedEarly.Load() != 1 {
		t.Fatal("normal release counted as early")
	}
}

func TestIsolatedRelay(t *testing.T) {
	p := &pool{active: make(map[int]*relay)}
	makeRelay := func(port int, user string) *relay {
		r := &relay{PacketConn: &recordConn{}, pool: p, user: user, port: port}
		p.active[port] = r
		return r
	}
	a := makeRelay(31000, "host")
	b := makeRelay(31001, "viewer")
	same := makeRelay(31002, "host")
	valid := &net.UDPAddr{IP: loopback, Port: b.port}
	for _, addr := range []net.Addr{
		&net.UDPAddr{IP: loopback, Port: 1},
		&net.UDPAddr{IP: loopback, Port: a.port},
		&net.UDPAddr{IP: loopback, Port: same.port},
		&net.UDPAddr{IP: net.ParseIP("127.0.0.2"), Port: b.port},
		&net.UDPAddr{IP: net.ParseIP("::1"), Port: b.port},
		&net.UDPAddr{IP: net.ParseIP("203.0.113.20"), Port: b.port},
		&net.TCPAddr{IP: loopback, Port: b.port},
	} {
		if _, err := a.WriteTo([]byte{1}, addr); !errors.Is(err, denied) {
			t.Fatalf("unowned destination %v accepted", addr)
		}
	}
	if _, err := a.WriteTo([]byte{1}, valid); err != nil {
		t.Fatal(err)
	}
	if err := b.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := a.WriteTo([]byte{1}, valid); !errors.Is(err, denied) {
		t.Fatal("closed allocation was reachable")
	}
	if p.late.Load() != 1 || p.blocked.Load() != 8 {
		t.Fatal("only the write to the closed destination should be marked late")
	}
	if c := a.PacketConn.(*recordConn); c.sent != 1 {
		t.Fatalf("expected one authorized write, got %d", c.sent)
	}
}

func TestNoOutboundTCP(t *testing.T) {
	p := &pool{}
	if _, _, err := p.AllocateListener(turn.AllocateListenerConfig{}); !errors.Is(err, denied) {
		t.Fatal("unexpected TCP listener")
	}
	if _, err := p.AllocateConn(turn.AllocateConnConfig{}); !errors.Is(err, denied) {
		t.Fatal("unexpected TCP dial")
	}
}

func TestRemainingByClientTransport(t *testing.T) {
	p := &pool{active: make(map[int]*relay)}
	var pending []net.PacketConn
	for _, udp := range []bool{true, false, true} {
		g := generator{pool: p, viaUDP: udp}
		c, _, err := g.AllocatePacketConn(turn.AllocateListenerConfig{Network: "udp4", UserID: "test"})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = c.Close() })
		pending = append(pending, c)
	}
	for i, want := range [][2]int{{2, 1}, {1, 1}, {1, 0}, {0, 0}} {
		if i > 0 {
			if err := pending[i-1].Close(); err != nil {
				t.Fatal(err)
			}
		}
		udp, tcp, total := p.remaining()
		if udp != want[0] || tcp != want[1] || total != 2 {
			t.Fatalf("step %d: UDP=%d TCP=%d UDP total=%d", i, udp, tcp, total)
		}
	}
}

func TestSinglePair(t *testing.T) {
	p := &pool{active: make(map[int]*relay)}
	var all []*relay
	for i, user := range []string{"A", "B", "A", "B"} {
		r := &relay{PacketConn: &recordConn{}, pool: p, user: user, port: 40000 + i, impaired: i >= 2}
		p.active[r.port] = r
		all = append(all, r)
	}
	for _, a := range all {
		for _, b := range all {
			if a.user == b.user {
				continue
			}
			if n, err := a.WriteTo([]byte{1}, &net.UDPAddr{IP: loopback, Port: b.port}); err != nil || n != 1 {
				t.Fatal("unexpected visible write failure")
			}
		}
	}
	if p.dropped.Load() != 6 || p.forwarded.Load() != 2 || p.blocked.Load() != 0 {
		t.Fatal("only the intact pair should exchange datagrams in both directions")
	}
}
