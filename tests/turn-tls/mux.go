// Loopback proof only. The existing deployment continues to use Caddy on 443.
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
	cfg := &tls.Config{
		Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12,
		NextProtos: []string{turnALPN, "http/1.1"},
		GetConfigForClient: func(hello *tls.ClientHelloInfo) (*tls.Config, error) {
			if len(hello.SupportedProtos) > 1 && slices.Contains(hello.SupportedProtos, turnALPN) {
				return nil, errors.New("ambiguous TURN ALPN")
			}
			if os.Getenv("IRIS_CHECK_TURN_HELLO") == "1" && slices.Contains(hello.SupportedProtos, turnALPN) {
				fmt.Println("TURN-HELLO")
			}
			return nil, nil
		},
	}
	ln, err := net.Listen("tcp4", loopback+":0")
	if err != nil {
		log.Fatal(err)
	}
	defer ln.Close()
	fmt.Println(ln.Addr().(*net.TCPAddr).Port)
	for {
		conn, err := ln.Accept()
		if err != nil {
			log.Fatal(err)
		}
		go serve(tls.Server(conn, cfg), signal, relay, roots)
	}
}
