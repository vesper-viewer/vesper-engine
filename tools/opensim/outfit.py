# SPDX-License-Identifier: MPL-2.0
"""Gives a new account a saved outfit of plain boxes. Run it before the first login."""

import sqlite3
import sys

avatar, count = sys.argv[1], int(sys.argv[2])
OBJECT, LINK, CURRENT_OUTFIT, SHOWN_AS_OBJECT, SHOWN_AS_CLOTHING = 6, 24, 46, 6, 18
MAY_COPY = 647168
NOBODY = "00000000-0000-0000-0000-000000000000"
SHAPE = "c4a20000-0000-4000-8000-000000000000"
BOX = f"""<SceneObjectGroup><RootPart><SceneObjectPart>
<CreatorID><UUID>{avatar}</UUID></CreatorID><UUID><UUID>{SHAPE}</UUID></UUID>
<Name>Box</Name><GroupPosition><X>0</X><Y>0</Y><Z>0</Z></GroupPosition>
<Shape><ProfileCurve>1</ProfileCurve><PathCurve>16</PathCurve><PCode>9</PCode>
<PathScaleX>100</PathScaleX><PathScaleY>100</PathScaleY></Shape>
<Scale><X>0.1</X><Y>0.1</Y><Z>0.1</Z></Scale>
<OwnerID><UUID>{avatar}</UUID></OwnerID><BaseMask>{MAY_COPY}</BaseMask>
<OwnerMask>{MAY_COPY}</OwnerMask></SceneObjectPart></RootPart><OtherParts/></SceneObjectGroup>"""


def numbered(kind, index):
    return f"c4a2000{kind}-0000-4000-8000-{index:012x}"


with sqlite3.connect("Asset.db", timeout=20) as assets:
    assets.execute(
        "INSERT INTO assets (UUID, Name, Description, Type, Local, Temporary, CreatorID, Data) "
        "VALUES (?, 'Box', '', ?, 0, 0, ?, ?)",
        (SHAPE, OBJECT, avatar, BOX.encode()),
    )

with sqlite3.connect("inventory.db", timeout=20) as inventory:

    def folder(kind):
        found = inventory.execute(
            "SELECT folderID FROM inventoryfolders WHERE agentID = ? AND type = ?",
            (avatar, kind),
        )
        return found.fetchone()[0]

    def add(id, parent, kind, shown_as, target, name):
        inventory.execute(
            "INSERT INTO inventoryitems (assetID, assetType, inventoryName, inventoryDescription, "
            "inventoryNextPermissions, inventoryCurrentPermissions, invType, creatorID, "
            "inventoryBasePermissions, inventoryEveryOnePermissions, inventoryID, parentFolderID, "
            "avatarID) VALUES (?, ?, ?, '', ?, ?, ?, ?, ?, 0, ?, ?, ?)",
            (target, kind, name, MAY_COPY, MAY_COPY, shown_as, avatar, MAY_COPY)
            + (id, parent, avatar),
        )

    objects, outfit = folder(OBJECT), folder(CURRENT_OUTFIT)
    for index in range(1, count + 1):
        item = numbered(1, index)
        add(item, objects, OBJECT, SHOWN_AS_OBJECT, SHAPE, f"Box {index}")
        add(numbered(2, index), outfit, LINK, SHOWN_AS_OBJECT, item, f"Box {index}")
    first, deleted = numbered(1, 1), numbered(1, 0x999)
    add(numbered(3, 1), outfit, LINK, SHOWN_AS_OBJECT, first, "Box 1 again")
    add(numbered(3, 2), outfit, LINK, SHOWN_AS_OBJECT, deleted, "Deleted box")
    add(numbered(3, 3), outfit, LINK, SHOWN_AS_CLOTHING, NOBODY, "Shirt")
print(f"Saved an outfit of {count} boxes, a second link, a broken link and a shirt")
