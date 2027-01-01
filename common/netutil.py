"""Utilitaires réseau partagés par l'agent et le hub (stdlib uniquement)."""
import ipaddress, socket
from urllib.parse import urlsplit

def allowed_host(header):
    # Sans mot de passe : refuser les noms de domaine inconnus (DNS rebinding)
    name = (urlsplit("//" + header).hostname or "").rstrip(".")
    if (name and "." not in name and ":" not in name) or name in ("host.docker.internal",) or name.endswith((".ts.net", ".local")):
        return True
    try:
        ipaddress.ip_address(name)
        return True
    except ValueError:
        return False

def parse_networks(text):
    """'192.168.1.0/24, 100.64.0.0/10' -> liste de réseaux. Vide : aucune restriction."""
    return [ipaddress.ip_network(p.strip(), strict=False) for p in (text or "").split(",") if p.strip()]

def client_allowed(ip, networks):
    if not networks:
        return True
    try:
        addr = ipaddress.ip_address(ip.split("%")[0])
    except ValueError:
        return False
    return any(addr in n for n in networks)

def port_open(host, port, timeout=0.5):
    with socket.socket() as s:
        s.settimeout(timeout)
        return s.connect_ex((host, int(port))) == 0

def magic_packet(mac):
    raw = bytes.fromhex(mac.replace(":", "").replace("-", "").strip())
    if len(raw) != 6:
        raise ValueError("Adresse MAC invalide")
    return b"\xff" * 6 + raw * 16

def send_wol(mac, broadcast="255.255.255.255", port=9):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        s.sendto(magic_packet(mac), (broadcast, int(port)))
