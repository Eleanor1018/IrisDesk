package main

import (
	"errors"
	"net"
	"testing"

	"github.com/pion/turn/v5"
)

type recordConn struct {
	net.PacketConn
	sent int
}

func (c *recordConn) WriteTo(data []byte, _ net.Addr) (int, error) {
	c.sent++
	return len(data), nil
}

func (c *recordConn) Close() error { return nil }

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
