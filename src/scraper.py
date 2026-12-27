import re
import requests
from bs4 import BeautifulSoup

HEADERS = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36",
    "Accept-Language": "es-ES,es;q=0.9,en;q=0.8",
    "Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8",
}

def get_product_info(url: str):
    """
    Identifica la tienda y extrae el título y el precio actual de forma ligera.
    """
    try:
        response = requests.get(url, headers=HEADERS, timeout=10)
        if response.status_code != 200:
            return None, f"Error HTTP: {response.status_code}"

        soup = BeautifulSoup(response.text, "lxml")
        
        if "amazon." in url:
            return _parse_amazon(soup)
        elif "pccomponentes." in url:
            return _parse_pccomponentes(soup)
        else:
            return None, "Tienda no soportada"
            
    Exception as e:
        return None, f"Excepción de red: {str(e)}"

def _parse_amazon(soup: BeautifulSoup):

    title_el = soup.select_one("#productTitle")
    title = title_el.get_text(strip=True) if title_el else "Producto Amazon"

    price = None
    price_el = soup.select_one(".a-price .a-offscreen")
    if price_el:
        price = _clean_price(price_el.get_text())
    
    if not price:
        # Fallback alternativo
        alt_price = soup.select_one("#priceblock_ourprice, #priceblock_dealprice")
        if alt_price:
            price = _clean_price(alt_price.get_text())

    if not price:
        return None, "No se pudo extraer el precio de Amazon (posible bloqueo anti-bot)"

    return {"title": title, "price": price}, None

def _parse_pccomponentes(soup: BeautifulSoup):

    title_el = soup.select_one("h1")
    title = title_el.get_text(strip=True) if title_el else "Producto PC Componentes"

    price = None
    price_el = soup.select_one("[data-testid='product-price'], .pcc-precio-actual, span.price")
    if price_el:
        price = _clean_price(price_el.get_text())

    if not price:
        return None, "No se pudo extraer el precio de PC Componentes"

    return {"title": title, "price": price}, None

def _clean_price(price_str: str) -> float:

    clean = re.sub(r"[^\d,\.]", "", price_str)

    if "," in clean and "." in clean:
        if clean.find(",") > clean.find("."):
            clean = clean.replace(".", "").replace(",", ".")
        else:
            clean = clean.replace(",", "")
    elif "," in clean:
        clean = clean.replace(",", ".")
    try:
        return float(clean)
    except ValueError:
        return 0.0
