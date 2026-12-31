// Loopback fixture for WSS and the desktop's shared-port TURN/TLS transport.
package main

import (
	"crypto/tls"
	"crypto/x509"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"os"
	"slices"
	"strconv"
	"time"
)

const (
	loopback = "127.0.0.1"
	turnALPN = "stun.turn" // RFC 7443
)

func local(port string) string {
	n, err := strconv.Atoi(port)
	if err != nil || n < 1024 || n > 65535 {
		log.Fatal("expected an ephemeral port")
	}
	return net.JoinHostPort(loopback, strconv.Itoa(n))
}

func serve(front *tls.Conn, signal, relay string, roots *x509.CertPool) {
	defer front.Close()
	// Limit the lifetime of every socket in the fixture, including idle probes.
	deadline := time.Now().Add(25 * time.Second)
	front.SetDeadline(deadline)
	if front.Handshake() != nil {
		return
	}

	// Check the initial request before opening a backend connection. There is
	// no protocol fallback once the TLS handshake has selected a service.
	var prefix [4]byte
	if _, err := io.ReadFull(front, prefix[:]); err != nil {
		return
	}
	dialer := &net.Dialer{Deadline: deadline}
	var back net.Conn
	var err error
	switch front.ConnectionState().NegotiatedProtocol {
	case turnALPN:
		if prefix[0] != 0 || prefix[1] != 3 { // TURN Allocate request
			return
		}
		back, err = dialer.Dial("tcp4", relay)
	case "", "http/1.1":
		if string(prefix[:]) != "GET " {
			if os.Getenv("IRIS_LAB_RELAY_CASE") == "no-alpn" {
				fmt.Println("UNEXPECTED-DATA")
			}
			return
		}
		back, err = tls.DialWithDialer(dialer, "tcp4", signal, &tls.Config{
			ServerName: loopback, RootCAs: roots, MinVersion: tls.VersionTLS12,
		})
	default:
		return
	}
	if err != nil {
		return
	}
	defer back.Close()
	// The harness counts successful upstream dials, including any accidental
	// dial caused by a negative test. Never print request bytes.
	if back.RemoteAddr().String() == relay {
		fmt.Println("TURN")
	} else {
		fmt.Println("WSS")
	}
	back.SetDeadline(deadline)
	if _, err = back.Write(prefix[:]); err != nil {
		return
	}
	go func() {
		io.Copy(back, front)
		back.Close()
	}()
	io.Copy(front, back)
}

// Make the independently authorized legacy TCP relay reachable only for
// the fallback test. It never receives a TLS handshake or WSS traffic.
func legacyRelay(front net.Conn, relay string) {
	defer front.Close()
	deadline := time.Now().Add(25 * time.Second)
	front.SetDeadline(deadline)
	back, err := net.DialTimeout("tcp4", relay, time.Second)
	if err != nil {
		return
	}
	defer back.Close()
	back.SetDeadline(deadline)
	fmt.Println("LEGACY")
	go func() {
		io.Copy(back, front)
		back.Close()
	}()
	io.Copy(front, back)
}

func accept(ln net.Listener, serve func(net.Conn)) {
	for {
		conn, err := ln.Accept()
		if err != nil {
			return
		}
		go serve(conn)
	}
}

func main() {
	if len(os.Args) != 3 {
		log.Fatal("expected local signaling and TURN ports")
	}
	signal, relay := local(os.Args[1]), local(os.Args[2])
	cert, err := tls.LoadX509KeyPair("api.crossdesk.cn_bundle.crt", "api.crossdesk.cn.key")
	if err != nil {
		log.Fatal(err)
	}
	roots := x509.NewCertPool()
	ca, err := os.ReadFile("fixture.crt")
	if err != nil || !roots.AppendCertsFromPEM(ca) {
		log.Fatal("missing fixture CA")
	}
	test := os.Getenv("IRIS_LAB_RELAY_CASE")
	cfg := &tls.Config{
		Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12,
		NextProtos: []string{turnALPN, "http/1.1"},
		GetConfigForClient: func(hello *tls.ClientHelloInfo) (*tls.Config, error) {
			if len(hello.SupportedProtos) > 1 && slices.Contains(hello.SupportedProtos, turnALPN) {
				return nil, errors.New("ambiguous TURN ALPN")
			}
			if test != "" && slices.Contains(hello.SupportedProtos, turnALPN) {
				fmt.Println("TURN-HELLO")
				switch test {
				case "no-alpn":
					return &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12}, nil
				case "wrong-ip":
					wrong, err := tls.LoadX509KeyPair("wrong/api.crossdesk.cn_bundle.crt", "wrong/api.crossdesk.cn.key")
					if err != nil {
						return nil, err
					}
					return &tls.Config{Certificates: []tls.Certificate{wrong}, MinVersion: tls.VersionTLS12,
						NextProtos: []string{turnALPN}}, nil
				}
			}
			return nil, nil
		},
	}
	serveTLS := func(conn net.Conn) { serve(tls.Server(conn, cfg), signal, relay, roots) }
	// Only the front door changes family. Pion and the WSS backend remain
	// isolated on 127.0.0.1, just like the shared-port production gateway.
	network, bind := "tcp4", loopback
	if test != "" && os.Getenv("IRIS_LAB_IPV6") == "1" {
		network, bind = "tcp6", "::1"
	}
	port := "0"
	if test != "" {
		port = "24443"
	}
	if test == "dense" {
		extra, err := net.Listen(network, net.JoinHostPort(bind, "28443"))
		if err != nil {
			log.Fatal(err)
		}
		defer extra.Close()
		go accept(extra, serveTLS)
	}
	if test == "fallback" {
		legacy, err := net.Listen(network, net.JoinHostPort(bind, "3478"))
		if err != nil {
			log.Fatal(err)
		}
		defer legacy.Close()
		go accept(legacy, func(conn net.Conn) { legacyRelay(conn, relay) })
	}
	ln, err := net.Listen(network, net.JoinHostPort(bind, port))
	if err != nil {
		log.Fatal(err)
	}
	defer ln.Close()
	fmt.Println(ln.Addr().(*net.TCPAddr).Port)
	accept(ln, serveTLS)
}
