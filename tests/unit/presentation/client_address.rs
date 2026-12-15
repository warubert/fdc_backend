use super::client_ip;
use crate::config::IpNetwork;
use axum::http::{HeaderMap, HeaderValue};
use std::{net::IpAddr, str::FromStr};

fn ip(value: &str) -> IpAddr {
    value
        .parse()
        .unwrap_or_else(|error| panic!("test IP must parse: {error}"))
}

fn proxies(values: &[&str]) -> Vec<IpNetwork> {
    values
        .iter()
        .map(|value| IpNetwork::from_str(value).unwrap_or_else(|error| panic!("{error}")))
        .collect()
}

fn forwarded(values: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(
            "x-forwarded-for",
            HeaderValue::from_str(value).unwrap_or_else(|error| panic!("{error}")),
        );
    }
    headers
}

#[test]
fn untrusted_peer_ignores_forwarded_header() {
    let headers = forwarded(&["198.51.100.7"]);
    assert_eq!(
        client_ip(ip("203.0.113.9"), &headers, &proxies(&["10.0.0.0/8"])),
        ip("203.0.113.9")
    );
    assert_eq!(client_ip(ip("10.0.0.1"), &headers, &[]), ip("10.0.0.1"));
}

#[test]
fn trusted_peer_uses_rightmost_untrusted_forwarded_address() {
    let trusted = proxies(&["10.0.0.0/8"]);
    let headers = forwarded(&["spoofed, 192.0.2.1", "198.51.100.7, 10.1.1.1"]);
    assert_eq!(
        client_ip(ip("10.0.0.2"), &headers, &trusted),
        ip("198.51.100.7")
    );
}

#[test]
fn trusted_peer_falls_back_to_socket_without_usable_client() {
    let trusted = proxies(&["10.0.0.0/8"]);
    let peer = ip("10.0.0.2");
    assert_eq!(client_ip(peer, &HeaderMap::new(), &trusted), peer);
    assert_eq!(client_ip(peer, &forwarded(&["10.3.3.3"]), &trusted), peer);
    assert_eq!(client_ip(peer, &forwarded(&["not-an-ip"]), &trusted), peer);
    assert_eq!(client_ip(peer, &forwarded(&[""]), &trusted), peer);
}

#[test]
fn addresses_are_canonicalized() {
    let trusted = proxies(&["10.0.0.0/8"]);
    assert_eq!(
        client_ip(
            ip("::ffff:10.0.0.2"),
            &forwarded(&["::ffff:198.51.100.7"]),
            &trusted
        ),
        ip("198.51.100.7")
    );
}
