# /// script
# dependencies = ["pikepdf"]
# ///
"""Makes the test PDFs in tests/fixtures. Run: uv run scripts/make_fixtures.py"""
from pathlib import Path

import pikepdf
from pikepdf import Array, Dictionary, Name, String

OUT = Path(__file__).parent.parent / "tests" / "fixtures"


def document(fields, inline_form=False, pages=2):
    pdf = pikepdf.new()
    font = pdf.make_indirect(
        Dictionary(Type=Name.Font, Subtype=Name.Type1, BaseFont=Name.Helvetica)
    )
    for number in range(1, pages + 1):
        page = pdf.add_blank_page(page_size=(595, 842))
        page.Resources = Dictionary(Font=Dictionary(F1=font))
        page.Contents = pdf.make_stream(
            f"BT /F1 14 Tf 72 760 Td (Test agreement, page {number}) Tj ET".encode()
        )
    # These characters need escapes when software writes the object again.
    pdf.Root.PieceInfo = Dictionary({"/App Data": Dictionary(Note=String(r"a) b \ (c"))})
    if fields is None:
        return pdf
    items = []
    for name, page, rect, extra in fields:
        widget = pdf.make_indirect(
            Dictionary(
                Type=Name.Annot, Subtype=Name.Widget, FT=Name.Sig, T=String(name),
                TU=String(r"Sign here (both) \ parties)"), F=4, Rect=Array(rect),
                P=pdf.pages[page].obj, **extra,
            )
        )
        items.append(widget)
        annots = pdf.pages[page].obj.get("/Annots", Array())
        annots.append(widget)
        pdf.pages[page].obj.Annots = annots
    form = Dictionary(Fields=Array(items), DA=String("/Helv 0 Tf (x) 0 g"))
    pdf.Root.AcroForm = form if inline_form else pdf.make_indirect(form)
    return pdf


buyer = ("Buyer", 0, [72, 100, 252, 160], {})
seller = ("Seller", 0, [320, 160, 500, 100], {})  # corners in reverse order
plain = pikepdf.ObjectStreamMode.disable
compact = pikepdf.ObjectStreamMode.generate
OUT.mkdir(parents=True, exist_ok=True)
document(None).save(OUT / "no-form.pdf", object_stream_mode=plain)
document([buyer, seller]).save(OUT / "two-fields.pdf", object_stream_mode=plain)
document([("Buyer", 11, [320, 100, 500, 160], {})], pages=12).save(OUT / "twelve-pages.pdf", object_stream_mode=plain)
document([buyer, seller], True).save(OUT / "two-fields-compact.pdf", object_stream_mode=compact)
document([("Buyer", 0, [72, 100, 252, 160], {"Lock": Dictionary(Type=Name.SigFieldLock, Action=Name.All)}), seller]
).save(OUT / "lock-all.pdf", object_stream_mode=plain)
document([("Buyer", 0, [72, 100, 252, 160], {"SV": Dictionary(Type=Name.SV, Ff=2, SubFilter=Array([Name("/x")]))})]
).save(OUT / "seed-value.pdf", object_stream_mode=plain)
document([buyer]).save(OUT / "encrypted.pdf", encryption=pikepdf.Encryption(owner="o", user=""))

certified = document([buyer])
certified.Root.Perms = Dictionary(DocMDP=certified.make_indirect(Dictionary(
    Type=Name.Sig, Reference=Array([Dictionary(Type=Name.SigRef, TransformMethod=Name.DocMDP,
    TransformParams=Dictionary(Type=Name.TransformParams, P=1, V=Name("/1.2")))]))))
certified.save(OUT / "no-changes.pdf", object_stream_mode=plain)

# A field with a parent and a separate widget, as some form tools make it.
nested = document([])
page = nested.pages[1].obj
child = nested.make_indirect(Dictionary(T=String("director")))
parent = nested.make_indirect(Dictionary(T=String("company"), FT=Name.Sig, Kids=Array([child])))
widget = nested.make_indirect(Dictionary(Type=Name.Annot, Subtype=Name.Widget, F=4,
    Rect=Array([72, 300, 252, 360]), Parent=child, P=page))
child.Parent, child.Kids, page.Annots = parent, Array([widget]), Array([widget])
nested.Root.AcroForm.Fields.append(parent)
nested.save(OUT / "nested-field.pdf", object_stream_mode=plain)

# Scanners and landscape pages use a rotation. The parent node holds it here.
rotated = document(None)
rotated.Root.Pages.Rotate = 90
rotated.save(OUT / "rotated.pdf", object_stream_mode=plain)
