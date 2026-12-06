"""Generate New Vitas' unsigned Vita trophy set from a local cooked catalog."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
import xml.etree.ElementTree as xml
import zlib


COMM_ID = "NVTS00001_00"
LANGUAGES = {1: "english", 2: "french", 3: "spanish", 4: "german", 5: "italian", 18: "english"}
GROUPS = ("Dead Money", "Honest Hearts", "Old World Blues", "Lonesome Road", "Gun Runners' Arsenal")
PLATINUM = {
    "english": ("Mojave legend", "Earn every trophy in the base game."),
    "spanish": ("Leyenda del Mojave", "Consigue todos los trofeos del juego base."),
    "french": ("Légende du Mojave", "Obtenez tous les trophées du jeu de base."),
    "german": ("Legende der Mojave", "Sammle alle Trophäen des Hauptspiels."),
    "italian": ("Leggenda del Mojave", "Ottieni tutti i trofei del gioco base."),
}


def group(trophy):
    return (trophy - 51) // 5 + 1 if trophy > 50 else 0


def grade(trophy):
    if trophy == 0:
        return "P"
    if trophy in (3, 30):
        return "G"
    if trophy in (5, 9, 28, 38, 39, 40, 41, 52, 56, 64, 68, 75):
        return "S"
    return "B"


def describe(trophy, title, lang):
    if 31 <= trophy <= 50:
        return {"english": "Finish the quest «{}».", "spanish": "Termina la misión «{}».",
                "french": "Terminez la quête « {} ».", "german": "Beende die Quest „{}“.",
                "italian": "Porta a termine la missione «{}»."}[lang].format(title)
    base = (
        ("Advance to level 10.", "Alcanza el nivel 10."),
        ("Advance to level 20.", "Alcanza el nivel 20."),
        ("Advance to level 30.", "Alcanza el nivel 30."),
        ("Get your first companion to join you.", "Recluta a tu primer compañero."),
        ("Get each companion to join you.", "Recluta a todos los compañeros."),
        ("Make 20 objects with the crafting system.", "Fabrica 20 objetos."),
        ("Fit 20 modifications to weapons.", "Instala 20 modificaciones de armas."),
        ("Find 50 locations in the wasteland.", "Descubre 50 ubicaciones."),
        ("Find 125 locations in the wasteland.", "Descubre 125 ubicaciones."),
        ("Find every base-game snow globe.", "Encuentra todas las bolas de nieve del juego base."),
        ("Earn 10,000 caps by trading goods.", "Consigue 10.000 chapas vendiendo mercancía."),
        ("Deal a total of 10,000 damage using Energy Weapons.", "Inflige 10.000 puntos de daño con armas de energía."),
        ("Deal a total of 10,000 damage using Explosives.", "Inflige 10.000 puntos de daño con explosivos."),
        ("Deal a total of 10,000 damage using Guns.", "Inflige 10.000 puntos de daño con armas de fuego."),
        ("Open 25 locks with lockpicks.", "Abre 25 cerraduras con ganzúas."),
        ("Restore 10,000 HP using Stimpaks.", "Recupera 10.000 PS con estimulantes."),
        ("Deal a total of 10,000 damage using Melee Weapons.", "Inflige 10.000 puntos de daño con armas cuerpo a cuerpo."),
        ("Make 30 repairs to your equipment.", "Realiza 30 reparaciones de equipo."),
        ("Break into 25 computer terminals.", "Piratea 25 terminales."),
        ("Pickpocket successfully 50 times.", "Roba 50 veces de bolsillos ajenos."),
        ("Pass 50 Speech checks in dialogue.", "Supera 50 pruebas de Conversación."),
        ("Restore 10,000 HP by eating food.", "Recupera 10.000 PS con comida."),
        ("Deal a total of 10,000 damage using Unarmed.", "Inflige 10.000 puntos de daño con Desarmado."),
        ("Take three wins in Caravan.", "Gana tres partidas de Caravana."),
        ("Spin a slot machine ten times.", "Juega diez veces a las tragaperras."),
        ("Make ten roulette bets.", "Haz diez apuestas en la ruleta."),
        ("Finish ten blackjack hands.", "Juega diez manos de blackjack."),
        ("Take 30 wins in Caravan.", "Gana 30 partidas de Caravana."),
        ("Win enough to be barred by all three casinos on the Strip.", "Gana lo suficiente para que te veten en los tres casinos del Strip."),
        ("Finish the campaign with Hardcore enabled throughout.", "Termina la campaña con el modo Difícil activado durante toda la partida."),
    )
    dlc = (
        ("Assemble the three members of the Sierra Madre crew.", "Reúne a los tres integrantes del equipo del Sierra Madre."),
        ("Face Elijah at the Sierra Madre vault.", "Enfréntate a Elijah en la cámara acorazada del Sierra Madre."),
        ("Bring the Sierra Madre gala to its conclusion.", "Lleva a término la gala del Sierra Madre."),
        ("Leave Elijah locked inside the vault.", "Deja a Elijah encerrado en la cámara acorazada."),
        ("Gather 500 of the Sierra Madre's chips.", "Reúne 500 fichas del Sierra Madre."),
        ("Help the evacuation from Zion succeed.", "Completa la evacuación de Zion."),
        ("Investigate the White Legs' presence in Zion.", "Investiga la presencia de los Piernas Blancas en Zion."),
        ("Defeat the White Legs in Zion.", "Derrota a los Piernas Blancas en Zion."),
        ("Enter Zion Valley.", "Llega al valle de Zion."),
        ("Deliver supplies to Daniel and the Sorrows.", "Entrega provisiones a Daniel y los Afligidos."),
        ("Settle what to do with your heart in Big MT.", "Decide qué hacer con tu corazón en el Gran MT."),
        ("Bring every robotic assistant in the Sink back online.", "Reactiva a todos los asistentes robóticos del Lavadero."),
        ("Make the final decision about your brain.", "Toma la decisión final sobre tu cerebro."),
        ("Resolve the conflict at Big MT.", "Resuelve el conflicto en el Gran MT."),
        ("Retrieve the vertebral pulse frequency in X-8.", "Recupera la frecuencia del pulso vertebral en X-8."),
        ("Install every Divide upgrade for ED-E.", "Instala todas las mejoras de la Divisoria para ED-E."),
        ("Determine the fate of the Divide's inhabitants.", "Decide el destino de los habitantes de la Divisoria."),
        ("Complete your journey through the Divide.", "Termina tu viaje por la Divisoria."),
        ("Install every mod on the Divide's signature weapon.", "Instala todas las modificaciones del arma emblemática de la Divisoria."),
        ("Destroy every warhead in the Divide.", "Destruye todas las cabezas nucleares de la Divisoria."),
        ("Deal 10,000 damage with unique Mojave weapons.", "Inflige 10.000 puntos de daño con armas únicas del Mojave."),
        ("Deal 10,000 damage with weapons from the Gun Runners expansion.", "Inflige 10.000 puntos de daño con armas de la expansión de los Contrabandistas."),
        ("Finish three one-star Arsenal challenges.", "Completa tres desafíos de una estrella del Arsenal."),
        ("Finish three two-star Arsenal challenges.", "Completa tres desafíos de dos estrellas del Arsenal."),
        ("Finish three three-star Arsenal challenges.", "Completa tres desafíos de tres estrellas del Arsenal."),
    )
    notes = {"french": "Remplissez les conditions de ce défi dans New Vitas.",
             "german": "Erfülle die Bedingungen dieser Herausforderung in New Vitas.",
             "italian": "Soddisfa i requisiti di questa sfida in New Vitas."}
    if lang in notes:
        return notes[lang]
    objective = base[trophy - 1] if trophy <= 30 else dlc[trophy - 51]
    return objective[lang == "spanish"]


def manifest(catalog, lang=None):
    root = xml.Element("trophyconf", version="1.1", platform="psp2", policy="large")
    xml.SubElement(root, "npcommid").text = COMM_ID
    xml.SubElement(root, "trophyset-version").text = "01.00"
    xml.SubElement(root, "parental-level", {"license-area": "default"}).text = "0"
    if lang:
        xml.SubElement(root, "title-name").text = "New Vitas"
        xml.SubElement(root, "title-detail").text = "New Vitas"
    for index, name in enumerate(GROUPS, 1):
        entry = xml.SubElement(root, "group", id=f"{index:03}")
        if lang:
            xml.SubElement(entry, "name").text = name
            xml.SubElement(entry, "detail").text = name
    for trophy in range(76):
        original = catalog.get(str(trophy), {})
        trophy_group = group(trophy)
        attrs = dict(id=f"{trophy:03}", hidden="yes" if original.get("hidden") else "no",
                     ttype=grade(trophy), pid="000" if 1 <= trophy <= 50 else "-1")
        if trophy_group:
            attrs["gid"] = f"{trophy_group:03}"
        entry = xml.SubElement(root, "trophy", attrs)
        if lang:
            if trophy == 0:
                name, detail = PLATINUM[lang]
            else:
                name = original["names"].get(lang) or original["names"]["english"]
                detail = describe(trophy, name, lang)
            xml.SubElement(entry, "name").text = name
            xml.SubElement(entry, "detail").text = detail
    signature = b"<!--Sce-Np-Trophy-Signature: " + b"x" * 320 + b"-->\n"
    return signature + xml.tostring(root, encoding="utf-8", short_empty_elements=True) + b"\n"


DIGITS = ("75557", "26227", "71747", "71717", "55711", "74717", "74757", "71111", "75757", "75717")
PALETTES = {"B": (166, 99, 53), "S": (166, 181, 188), "G": (212, 163, 47), "P": (89, 193, 213)}


def badge(width, height, text, color):
    """An original indexed PNG. Matching medals are distinguished by their number and grade."""
    def chunk(tag, payload):
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", zlib.crc32(tag + payload))

    palette = bytes((18, 16, 14, 48, 38, 31, *color, 243, 222, 174))
    pixels = bytearray((width + 1) * height)
    cx, cy, radius = width // 2, height // 2, int(height * .42)
    for y in range(cy - radius, cy + radius + 1):
        extent = math.isqrt(radius * radius - (y - cy)**2)
        first = y * (width + 1) + 1
        pixels[first + cx - extent:first + cx + extent + 1] = bytes((2,)) * (2 * extent + 1)
        if abs(y - cy) <= radius - 8:
            inside = math.isqrt((radius - 8)**2 - (y - cy)**2)
            pixels[first + cx - inside:first + cx + inside + 1] = bytes((1,)) * (2 * inside + 1)
    scale = height // 24
    left = cx - ((len(text) * 4 - 1) * scale) // 2
    top = cy - 5 * scale // 2
    for i, digit in enumerate(text):
        for j, bits in enumerate(DIGITS[int(digit)]):
            for column in range(3):
                if int(bits) & (4 >> column):
                    x = left + (i * 4 + column) * scale
                    for row in range(scale):
                        start = (top + j * scale + row) * (width + 1) + 1 + x
                        pixels[start:start + scale] = bytes((3,)) * scale
    header = struct.pack(">IIBBBBB", width, height, 8, 3, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"PLTE", palette) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b"")


def pack(files):
    table = bytearray()
    contents = bytearray(64 + len(files) * 64)
    for name, payload in files.items():
        contents.extend(b"\0" * (-len(contents) % 16))
        table.extend(struct.pack(">32sQQI12x", name.encode("ascii"), len(contents), len(payload), 0))
        contents.extend(payload)
    contents[:64] = struct.pack(">IIQIII20x16x", 0xDCA24D00, 2, len(contents), len(files), 64, 0)
    contents[64:64 + len(table)] = table
    contents[28:48] = hashlib.sha1(contents).digest()
    return contents


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    catalog = json.loads(args.catalog.read_text(encoding="utf-8"))
    if set(catalog) != {str(n) for n in range(1, 76)}:
        raise ValueError("expected the 75 New Vegas achievement identifiers")
    files = {"TROPCONF.SFM": manifest(catalog), "TROP.SFM": manifest(catalog, "english")}
    files.update({f"TROP_{code:02}.SFM": manifest(catalog, name) for code, name in LANGUAGES.items()})
    files["ICON0.PNG"] = badge(320, 176, "75", PALETTES["G"])
    for index in range(1, 6):
        files[f"GR{index:03}.PNG"] = badge(320, 176, str(index), PALETTES["S"])
    for trophy in range(76):
        files[f"TROP{trophy:03}.PNG"] = badge(240, 240, str(trophy), PALETTES[grade(trophy)])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes(pack(files))
    print(f"{COMM_ID}: 76 trophies, {len(files)} packed entries -> {args.output}")


if __name__ == "__main__":
    main()
