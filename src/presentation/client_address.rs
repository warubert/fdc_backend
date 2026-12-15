//! Endereço do cliente para o limite de autenticação, considerando proxies confiáveis
//! (ADR-012, alterado pelo ADR-015).

use crate::config::IpNetwork;
use axum::http::HeaderMap;
use std::net::IpAddr;

const FORWARDED_FOR: &str = "x-forwarded-for";

/// Usa o endereço do socket, salvo quando ele é um proxy confiável: nesse caso, o endereço
/// mais à direita de `X-Forwarded-For` que não seja proxy confiável. Entradas inválidas ou
/// a ausência de um cliente utilizável retornam ao socket.
pub(crate) fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted: &[IpNetwork]) -> IpAddr {
    let peer = peer.to_canonical();
    let is_trusted = |ip: IpAddr| trusted.iter().any(|network| network.contains(ip));
    if !is_trusted(peer) {
        return peer;
    }
    let mut entries = Vec::new();
    for value in headers.get_all(FORWARDED_FOR) {
        let Ok(value) = value.to_str() else {
            return peer;
        };
        entries.extend(value.split(',').map(str::trim));
    }
    for entry in entries.into_iter().rev() {
        let Ok(ip) = entry.parse::<IpAddr>().map(|ip| ip.to_canonical()) else {
            return peer;
        };
        if !is_trusted(ip) {
            return ip;
        }
    }
    peer
}

#[cfg(test)]
#[path = "../../tests/unit/presentation/client_address.rs"]
mod tests;
