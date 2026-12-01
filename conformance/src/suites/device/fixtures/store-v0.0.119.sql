-- A device store Marfa v0.0.119 wrote, at store schema version 13, as a text dump. It is
-- frozen: never regenerate it, and never edit it. It holds a build to a store a release wrote.
--
-- Made on macOS by the published release marfa-0.0.119-darwin-arm64.tar.gz, its checksum checked
-- against marfa-0.0.119-checksums.txt. Its marfa-server was started with no test hooks on empty
-- folders (MARFA_DATABASE_PATH, MARFA_BLOB_PATH, MARFA_PORT, MARFA_LISTEN_HOST=127.0.0.1,
-- MARFA_CONTROL_SOCKET, a random MARFA_AUTH_SECRET). Over its private socket: update_check_enabled
-- set false, the owner claimed (conformance-owner), and two keys made with
-- `keys create --label L --source L --all-access --no-claims`, L being store-fixture and
-- store-fixture-spent. Then its marfa, with MARFA_NO_KEYCHAIN=1 and a HOME of its own:
--
--   1. `items create --type core.note` of alpha, bravo, charlie and delta, each with a title and a
--      body.
--   2. `device hydrate --type core.note --tier library --edge-type about`.
--   3. `device items create` of a note "accepted"; `items update` of bravo on the server and then
--      `device items update` of bravo at version 1; `items trash` and `items purge` of charlie on
--      the server and then `device items update` of charlie at version 1; `device drain`.
--   4. `device items update` of delta; the store-fixture-spent key revoked; `device drain` with it.
--   5. With no drain after: `device items create` of a note "waiting" with `--tag waiting-tag
--      --source-id waiting-key`; `device items update` of alpha; `device tags add` to alpha;
--      `device edges create` of an `about` edge from the new note to alpha; `device items trash`
--      of alpha.
--
-- Then the server was stopped with SIGTERM and the store written out with `sqlite3 core.sqlite
-- .dump` (SQLite 3.54.0), with PRAGMA user_version added at the end because .dump does not write
-- it. The two keys, their server and its instance no longer exist; the store holds no key, only
-- hashes of them.
--
-- The queue holds ten writes: one accepted, one merged, one refused (item_not_found), one blocked
-- (credential_refused) and six with no answer.
--
-- Loading it needs a connection with defensive mode off, because the dump writes the schema of its
-- full-text table and its shadow tables.
/* WARNING: Script requires that SQLITE_DBCONFIG_DEFENSIVE be disabled */
PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
INSERT INTO meta VALUES('store_id','01a2305a87b871ad92f94947953fe8fd');
INSERT INTO meta VALUES('release','0.0.119');
INSERT INTO meta VALUES('copy_revision','139');
INSERT INTO meta VALUES('types_stamp','7472F91C428678628CC6B0C3460A6DA7');
INSERT INTO meta VALUES('credential_source','{"credential":"aafe46de64da2ea8e36743329a507e1ac051d404fadabf8886033da1b8d8579b","source":"store-fixture"}');
INSERT INTO meta VALUES('copy_generation','1');
INSERT INTO meta VALUES('event_cursor','4');
INSERT INTO meta VALUES('reach','501c223e381e64da274cc6511569bda990930bc14501956eca89ed3356fe15c9');
INSERT INTO meta VALUES('instance_id','01a2305a-855c-70de-94db-c3fee69a784b');
INSERT INTO meta VALUES('server_origin','http://127.0.0.1:47319');
INSERT INTO meta VALUES('slice_types','["core.note"]');
INSERT INTO meta VALUES('slice_tier','library');
INSERT INTO meta VALUES('slice_edge_types','["about"]');
INSERT INTO meta VALUES('catalog_version','1');
INSERT INTO meta VALUES('item_listed/01a2305a-87a1-71dc-a222-17fac4d51cc1','true');
INSERT INTO meta VALUES('item_listed/01a2305a-878f-73d9-87d6-6e2ca71c6870','true');
INSERT INTO meta VALUES('item_listed/01a2305a-877d-76f7-865e-b1ffee3ea9b5','true');
INSERT INTO meta VALUES('item_listed/01a2305a-876c-7323-b1fe-c1e9ed037700','true');
INSERT INTO meta VALUES('synced_at','2026-12-01T06:46:09.108Z');
INSERT INTO meta VALUES('read_only_read_at','1796107569');
INSERT INTO meta VALUES('request_limit','1048576');
INSERT INTO meta VALUES('sent_as/01a2305a-87ed-7052-92a4-2ca23595a2b6','aafe46de64da2ea8e36743329a507e1ac051d404fadabf8886033da1b8d8579b');
INSERT INTO meta VALUES('item_listed/01a2305a-87ed-7052-92a4-2ca027f66752','true');
INSERT INTO meta VALUES('made/01a2305a-87ed-7052-92a4-2ca027f66752','1');
INSERT INTO meta VALUES('sent_as/01a2305a-8816-7168-8e70-7c375bacb584','aafe46de64da2ea8e36743329a507e1ac051d404fadabf8886033da1b8d8579b');
INSERT INTO meta VALUES('sent_as/01a2305a-8848-711f-b0de-5db7d13736a6','aafe46de64da2ea8e36743329a507e1ac051d404fadabf8886033da1b8d8579b');
INSERT INTO meta VALUES('sent_as/01a2305a-8892-7152-949f-30b1491328c3','747d230c1ea16e9ea079923e9fdf578af16065ced3f2cefb9ac595c7cd1b9a6e');
INSERT INTO meta VALUES('chosen_tier/01a2305a-88df-7603-957d-325d35e12944','library');
CREATE TABLE types (
  id TEXT PRIMARY KEY,
  parent TEXT,
  label TEXT,
  title_field TEXT,
  -- Copied out of `json` when the catalog is written, so a read need not parse it.
  thumbnail_field TEXT,
  json TEXT NOT NULL
);
INSERT INTO types VALUES('core.bookmark',NULL,'Bookmark','title',NULL,'{"description":"Something you saved from elsewhere, such as a link, a highlighted excerpt or a clipped paragraph.","guidance":"**Use for**\n\n- A web address to come back to.\n\n**Not for**\n\n- A copy of the page. Saved HTML is a `core.file.webpage`. The article''s own text is a `core.media.article`.\n- A passage highlighted in an item you already keep. That is a `core.highlight`, linked to the item with `excerpt-of`. A passage clipped with its web address belongs in this bookmark''s `body`.\n\n**Body**\n\n- `url` is the address. `title` is the page title. `body` is text you captured from it, such as a clipped paragraph. `notes` holds your own comments.\n\n**Edges**\n\n- `in-collection` runs from this bookmark to a `core.collection`, such as a reading list.","version":0,"fields":{"url":{"type":"url","label":"URL","description":"The address of the page you saved."},"body":{"type":"string","description":"The text you captured, such as a highlight, excerpt or clipping."},"title":{"type":"string","description":"The title of the saved content."},"description":{"type":"string","description":"A short summary of the saved content."},"source_url":{"type":"url","label":"Source URL","description":"Where the content was sourced from"},"source_title":{"type":"string","description":"Title of the source"},"author":{"type":"string","description":"Who created the original content"},"published_at":{"type":"datetime","label":"Published","description":"When the original content was published"},"image_url":{"type":"url","label":"Image URL","description":"Preview image"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"notes":{"type":"string","description":"Your own comments, kept apart from the saved content."}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Bookmarks","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"77c0d0d3c13fe43f6d3e9731a917a1d87efd87605786730c79e7702052237a22","id":"core.bookmark","label":"Bookmark","display_hints":{"title_field":"title","body_field":"body","icon":"lucide:bookmark"}}');
INSERT INTO types VALUES('core.collection',NULL,'Collection','title',NULL,'{"description":"A named group of items of any type, such as a reading list or the plans for a trip.","guidance":"**Use for**\n\n- A named group of items, such as a reading list, a watch list, or a project''s references.\n\n**Not for**\n\n- The items in the group. Each one is its own item.\n- Another collection. A collection does not nest.\n\n**Body**\n\n- `title` is required and is the group''s name. `description` says what the group is for.\n\n**Edges**\n\n- `in-collection` runs from each member to this collection. When saving a member, `in-collection` names this collection.","version":0,"fields":{"title":{"type":"string","description":"The name of the collection.","required":true},"description":{"type":"string","description":"What the collection is for."}},"merge_policy":{"default":"last_writer_wins"},"roles":["container"],"plural":"Collections","own_roles":["container"],"provenance":{"origin":"platform","plugin":null},"revision":"beb026c4170044f7dc75eb534bc0f6b806c3215345289b6264a920601d507977","id":"core.collection","label":"Collection","display_hints":{"title_field":"title","body_field":"description","icon":"lucide:layers"}}');
INSERT INTO types VALUES('core.conversation',NULL,'Conversation','title',NULL,'{"description":"A conversation, such as a chat with a person or an assistant. Its messages are the rows of its messages table.","version":0,"fields":{"title":{"type":"string","description":"The conversation''s name."}},"tables":{"messages":{"description":"The messages of the conversation, kept in the order they were sent.","order":"sent_at","columns":{"author":{"type":"string","description":"Who wrote the message, such as a name, a handle or `assistant`.","required":true},"text":{"type":"string","description":"What the message says. A message may have no text and only an attachment.","searchable":true},"sent_at":{"type":"datetime","description":"When the message was sent.","required":true},"attachment":{"type":"item","description":"A picture or other file the message carries.","type_constraints":["core.file"]}}}},"merge_policy":{"default":"last_writer_wins"},"plural":"Conversations","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"908e56eb186daf769a5a3ce32562b87d884eee64e7a329e66062ba0da1e6f679","id":"core.conversation","label":"Conversation","display_hints":{"title_field":"title","icon":"lucide:messages-square"}}');
INSERT INTO types VALUES('core.entity',NULL,'Entity','name',NULL,'{"description":"Someone or something with a name, such as a person, company, band, team, charity, brand, school or place.","version":0,"fields":{"name":{"type":"string","description":"The name to show for the entity.","required":true},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short description of the entity."},"emails":{"type":"array","description":"Email addresses. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"value":{"type":"email","label":"Email","description":"The email address","required":true},"label":{"type":"string","description":"What the entry is for, such as work or home"}}},"phones":{"type":"array","label":"Phone Numbers","description":"Phone numbers. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"value":{"type":"string","label":"Number","description":"The phone number, in E.164 form where known","required":true,"format":"phone"},"label":{"type":"string","description":"What the entry is for, such as work or home"}}},"addresses":{"type":"array","description":"Postal addresses. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"label":{"type":"string","description":"What the entry is for, such as work or home"},"street_address":{"type":"string","description":"Street line"},"locality":{"type":"string","description":"City or town"},"region":{"type":"string","description":"State, province, or county"},"postal_code":{"type":"string","description":"Postcode or ZIP code"},"country":{"type":"string","description":"Country name or code"}}},"image_url":{"type":"url","label":"Image URL","description":"Logo or brand image"},"legal_name":{"type":"string","description":"Official registered name"},"founded":{"type":"date","description":"Founding date (ISO 8601)"},"notes":{"type":"string","description":"Your own comments, kept apart from the entity''s details."}},"merge_policy":{"default":"last_writer_wins"},"plural":"Entities","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"d674036ea66073ac1bbe9d872f81a9346a5eed6d9165e7a21d6ff1813daaa7aa","id":"core.entity","label":"Entity","display_hints":{"title_field":"name","icon":"lucide:shapes"}}');
INSERT INTO types VALUES('core.entity.person','core.entity','Person',NULL,NULL,'{"merge_policy":{"default":"last_writer_wins"},"description":"A person, with their name, contact details and job.","version":0,"fields":{"name":{"type":"string","description":"The name to show for the entity.","required":true},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short description of the entity."},"emails":{"type":"array","description":"Email addresses. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"value":{"type":"email","label":"Email","description":"The email address","required":true},"label":{"type":"string","description":"What the entry is for, such as work or home"}}},"phones":{"type":"array","label":"Phone Numbers","description":"Phone numbers. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"value":{"type":"string","label":"Number","description":"The phone number, in E.164 form where known","required":true,"format":"phone"},"label":{"type":"string","description":"What the entry is for, such as work or home"}}},"addresses":{"type":"array","description":"Postal addresses. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"label":{"type":"string","description":"What the entry is for, such as work or home"},"street_address":{"type":"string","description":"Street line"},"locality":{"type":"string","description":"City or town"},"region":{"type":"string","description":"State, province, or county"},"postal_code":{"type":"string","description":"Postcode or ZIP code"},"country":{"type":"string","description":"Country name or code"}}},"image_url":{"type":"url","label":"Image URL","description":"Logo or brand image"},"legal_name":{"type":"string","description":"Official registered name"},"founded":{"type":"date","description":"Founding date (ISO 8601)"},"notes":{"type":"string","description":"Your own comments, kept apart from the entity''s details."},"given_name":{"type":"string","description":"Given (first) name"},"family_name":{"type":"string","description":"Family (last) name"},"middle_name":{"type":"string","description":"Middle or additional name"},"prefix":{"type":"string","description":"Honorific prefix (Dr, Mr, Prof)"},"suffix":{"type":"string","description":"Honorific suffix (PhD, Jr, OBE)"},"nickname":{"type":"string","description":"Familiar name or alias"},"organization":{"type":"string","description":"Associated organization"},"job_title":{"type":"string","description":"Position or job title"},"department":{"type":"string","description":"Department within the organization"},"birthday":{"type":"date","description":"Date of birth (ISO 8601)"},"pronouns":{"type":"string","description":"Pronouns"}},"plural":"People","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"babdcf0ce4973a91f76e5cf15b7f8c81e7035faeeeda7f4de1b8e286d6211837","id":"core.entity.person","parent":"core.entity","label":"Person","display_hints":{"icon":"lucide:user"}}');
INSERT INTO types VALUES('core.entity.place','core.entity','Place',NULL,NULL,'{"description":"A place, such as a cafe, an office or a city, with its address and coordinates.","version":0,"fields":{"name":{"type":"string","description":"The name to show for the entity.","required":true},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short description of the entity."},"emails":{"type":"array","description":"Email addresses. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"value":{"type":"email","label":"Email","description":"The email address","required":true},"label":{"type":"string","description":"What the entry is for, such as work or home"}}},"phones":{"type":"array","label":"Phone Numbers","description":"Phone numbers. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"value":{"type":"string","label":"Number","description":"The phone number, in E.164 form where known","required":true,"format":"phone"},"label":{"type":"string","description":"What the entry is for, such as work or home"}}},"addresses":{"type":"array","description":"Postal addresses. The first entry is the main one, and an entry''s label is free text, such as work or home.","items_type":"object","items_fields":{"label":{"type":"string","description":"What the entry is for, such as work or home"},"street_address":{"type":"string","description":"Street line"},"locality":{"type":"string","description":"City or town"},"region":{"type":"string","description":"State, province, or county"},"postal_code":{"type":"string","description":"Postcode or ZIP code"},"country":{"type":"string","description":"Country name or code"}}},"image_url":{"type":"url","label":"Image URL","description":"Logo or brand image"},"legal_name":{"type":"string","description":"Official registered name"},"founded":{"type":"date","description":"Founding date (ISO 8601)"},"notes":{"type":"string","description":"Your own comments, kept apart from the entity''s details."},"street_address":{"type":"string","description":"Street line"},"locality":{"type":"string","description":"City or town"},"region":{"type":"string","description":"State, province, or county"},"postal_code":{"type":"string","description":"Postcode or ZIP code"},"country":{"type":"string","description":"ISO 3166-1 alpha-2 country code","format":"iso3166"},"timezone":{"type":"string","label":"Time Zone","description":"IANA timezone"},"latitude":{"type":"number","description":"Latitude of the place."},"longitude":{"type":"number","description":"Longitude of the place."},"altitude":{"type":"number","description":"Altitude in meters above sea level"}},"merge_policy":{"default":"last_writer_wins"},"plural":"Places","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"0fd930e16a55f5665cc614aec9d4acf2ea0375e875dc5f5e258baba1f639e8ff","id":"core.entity.place","parent":"core.entity","label":"Place","display_hints":{"icon":"lucide:map-pin"}}');
INSERT INTO types VALUES('core.event',NULL,'Event','title',NULL,'{"description":"Something that happens at a time, such as a meeting, a flight or a birthday.","version":0,"fields":{"title":{"type":"string","description":"The name of the event.","required":true},"description":{"type":"string","description":"A short description of the event."},"starts_at":{"type":"datetime","label":"Starts","description":"When the event starts, as an ISO 8601 instant. `timezone` says which local time it means."},"ends_at":{"type":"datetime","label":"Ends","description":"When the event ends, as an ISO 8601 instant."},"duration":{"type":"number","description":"How long the event lasts, in seconds. For a repeating event with no `ends_at`, it is the length of each occurrence."},"place":{"type":"string","description":"Where the event happens, as a name or an address."},"latitude":{"type":"number","description":"Venue latitude"},"longitude":{"type":"number","description":"Venue longitude"},"url":{"type":"url","label":"URL","description":"A web page about the event."},"precision":{"type":"enum","description":"How much of the start is known, such as only the year, for an event dated from memory.","enum_values":["year","month","day","time"]},"status":{"type":"enum","description":"Whether the event will happen.","enum_values":["tentative","confirmed","canceled"]},"notes":{"type":"string","description":"Your own comments, kept apart from the event''s details."},"recurrence":{"type":"array","description":"RFC 5545 recurrence lines (RRULE, RDATE, EXDATE) that make the event repeat. Marfa works out the occurrences when they are read instead of storing them.","items_type":"string"},"all_day":{"type":"boolean","description":"True when the event lasts whole days rather than a span of time. Read the date from `starts_at` in the event''s `timezone`."},"timezone":{"type":"string","label":"Time Zone","description":"The IANA time zone the event keeps its local hour in, such as Europe/Berlin. A repeating event keeps that hour across daylight saving changes."},"end_timezone":{"type":"string","label":"End Time Zone","description":"The IANA time zone the event ends in, when it differs from `timezone`, such as a flight that lands in another zone."},"attendees":{"type":"array","description":"The people invited, one entry each. An entry has a name, an email or both, and the person''s reply.","items_type":"object","items_fields":{"name":{"type":"string","description":"The attendee''s name as the source gives it"},"email":{"type":"email","description":"The attendee''s email address"},"response":{"type":"enum","description":"The attendee''s reply to the invitation","enum_values":["needs_action","accepted","declined","tentative"]}}},"original_starts_at":{"type":"datetime","label":"Original Start","description":"For an event that replaces one occurrence of a repeating event, the start of the occurrence it replaces."}},"merge_policy":{"fields":{"notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Events","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"c238307e60accbee66573811550ef46c488eab79b4d874cda188ef40a8b89180","id":"core.event","label":"Event","display_hints":{"title_field":"title","body_field":"description","icon":"lucide:calendar"}}');
INSERT INTO types VALUES('core.file',NULL,'File','title',NULL,'{"description":"A file you keep, such as a PDF or a spreadsheet.","guidance":"**Use for**\n\n- A file you keep, such as a PDF or a spreadsheet.\n\n**Not for**\n\n- Text with no file. That is a `core.note`.\n- A web address with no saved file. That is a `core.bookmark`.\n\n**Body**\n\n- The file''s bytes are stored with it. `title` is its name. A saved HTML page is a `core.file.webpage`.\n\n**Edges**\n\n- `attached-to` runs from this file to the item it belongs to. When saving the file, `attached-to` names that item.","version":0,"fields":{"blob_ref":{"type":"string","label":"Blob Reference","description":"A reference to the file''s contents, written as sha256: followed by the hex digest.","required":true},"mime_type":{"type":"string","label":"MIME Type","description":"The file''s MIME type, such as application/pdf.","required":true},"title":{"type":"string","description":"The file''s name or title."},"description":{"type":"string","description":"What the file contains."},"url":{"type":"url","label":"URL","description":"Web address"},"source_url":{"type":"url","label":"Source URL","description":"Where the file came from."},"author":{"type":"string","description":"Who made the file."},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"notes":{"type":"string","description":"Your own comments, kept apart from the file''s details."},"extracted_text":{"type":"string","description":"Text the server reads out of the file, such as document text or the words in an image."},"executable":{"type":"boolean","description":"Whether the file may be run as a program. Absent means it may not."},"size_bytes":{"type":"integer","label":"Size","description":"The size of the file in bytes, set by the server once the instance holds the file''s bytes."}},"merge_policy":{"default":"last_writer_wins"},"plural":"Files","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"2ee0d05bd88caf724a8126b35cae83a3dacca42420f40cab261343c62bf08e20","id":"core.file","label":"File","display_hints":{"title_field":"title","icon":"lucide:file"}}');
INSERT INTO types VALUES('core.file.audio','core.file','Audio',NULL,NULL,'{"merge_policy":{"default":"last_writer_wins"},"description":"A recording, a music file or a voice memo.","version":0,"fields":{"blob_ref":{"type":"string","label":"Blob Reference","description":"A reference to the file''s contents, written as sha256: followed by the hex digest.","required":true},"mime_type":{"type":"string","label":"MIME Type","description":"The file''s MIME type, such as application/pdf.","required":true},"title":{"type":"string","description":"The file''s name or title."},"description":{"type":"string","description":"What the file contains."},"url":{"type":"url","label":"URL","description":"Web address"},"source_url":{"type":"url","label":"Source URL","description":"Where the file came from."},"author":{"type":"string","description":"Who made the file."},"language":{"type":"string","description":"BCP 47 language code of the speech.","format":"bcp47"},"notes":{"type":"string","description":"Your own comments, kept apart from the file''s details."},"extracted_text":{"type":"string","description":"Text the server reads out of the file, such as document text or the words in an image."},"executable":{"type":"boolean","description":"Whether the file may be run as a program. Absent means it may not."},"size_bytes":{"type":"integer","label":"Size","description":"The size of the file in bytes, set by the server once the instance holds the file''s bytes."},"duration":{"type":"number","description":"Length in seconds. The server fills it in from the file if you leave it out."}},"plural":"Audio","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"8a928712513e3965b66b43a92f360ee80e6d29c7b36c854536267df593110ff4","id":"core.file.audio","parent":"core.file","label":"Audio","display_hints":{"icon":"lucide:file-music"}}');
INSERT INTO types VALUES('core.file.image','core.file','Image',NULL,'thumbnail','{"description":"A photo, a screenshot or a diagram.","version":0,"fields":{"blob_ref":{"type":"string","label":"Blob Reference","description":"A reference to the file''s contents, written as sha256: followed by the hex digest.","required":true},"mime_type":{"type":"string","label":"MIME Type","description":"The file''s MIME type, such as application/pdf.","required":true},"title":{"type":"string","description":"The file''s name or title."},"description":{"type":"string","description":"What the file contains."},"url":{"type":"url","label":"URL","description":"Web address"},"source_url":{"type":"url","label":"Source URL","description":"Where the file came from."},"author":{"type":"string","description":"Who made the file."},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"notes":{"type":"string","description":"Your own comments, kept apart from the file''s details."},"extracted_text":{"type":"string","description":"Text the server reads out of the file, such as document text or the words in an image."},"executable":{"type":"boolean","description":"Whether the file may be run as a program. Absent means it may not."},"size_bytes":{"type":"integer","label":"Size","description":"The size of the file in bytes, set by the server once the instance holds the file''s bytes."},"width":{"type":"integer","description":"Width in pixels. The server fills it in from the file if you leave it out."},"height":{"type":"integer","description":"Height in pixels. The server fills it in from the file if you leave it out."},"latitude":{"type":"number","description":"Latitude of what the image shows."},"longitude":{"type":"number","description":"Longitude of what the image shows."},"altitude":{"type":"number","description":"The altitude of what the image shows, in meters."},"thumbnail":{"type":"thumbnail","description":"A small preview of the image, supplied by whoever saved it."}},"merge_policy":{"default":"last_writer_wins"},"plural":"Images","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"ee44f23f6378814ff14be37b864102ba0acf25a22daa4639c749a51818b3e1f7","id":"core.file.image","parent":"core.file","label":"Image","display_hints":{"icon":"lucide:file-image"}}');
INSERT INTO types VALUES('core.file.video','core.file','Video',NULL,NULL,'{"description":"A video file, such as a clip or a screen recording.","version":0,"fields":{"blob_ref":{"type":"string","label":"Blob Reference","description":"A reference to the file''s contents, written as sha256: followed by the hex digest.","required":true},"mime_type":{"type":"string","label":"MIME Type","description":"The file''s MIME type, such as application/pdf.","required":true},"title":{"type":"string","description":"The file''s name or title."},"description":{"type":"string","description":"What the file contains."},"url":{"type":"url","label":"URL","description":"Web address"},"source_url":{"type":"url","label":"Source URL","description":"Where the file came from."},"author":{"type":"string","description":"Who made the file."},"language":{"type":"string","description":"BCP 47 language code of the speech.","format":"bcp47"},"notes":{"type":"string","description":"Your own comments, kept apart from the file''s details."},"extracted_text":{"type":"string","description":"Text the server reads out of the file, such as document text or the words in an image."},"executable":{"type":"boolean","description":"Whether the file may be run as a program. Absent means it may not."},"size_bytes":{"type":"integer","label":"Size","description":"The size of the file in bytes, set by the server once the instance holds the file''s bytes."},"width":{"type":"integer","description":"Width in pixels. The server fills it in from the file if you leave it out."},"height":{"type":"integer","description":"Height in pixels. The server fills it in from the file if you leave it out."},"duration":{"type":"number","description":"Length in seconds. The server fills it in from the file if you leave it out."},"latitude":{"type":"number","description":"Latitude of what the video shows."},"longitude":{"type":"number","description":"Longitude of what the video shows."},"altitude":{"type":"number","description":"The altitude of what the video shows, in meters."}},"merge_policy":{"default":"last_writer_wins"},"plural":"Videos","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"e8184104773698e2395807f1eb84c35f48d65287bcb207e2f907dfd4040f5020","id":"core.file.video","parent":"core.file","label":"Video","display_hints":{"icon":"lucide:file-video-camera"}}');
INSERT INTO types VALUES('core.file.webpage','core.file','Web Page','title',NULL,'{"description":"A web page saved as an HTML file, such as a report an agent wrote.","version":0,"fields":{"blob_ref":{"type":"string","label":"Blob Reference","description":"A reference to the file''s contents, written as sha256: followed by the hex digest.","required":true},"mime_type":{"type":"string","label":"MIME Type","description":"The file''s MIME type, such as application/pdf.","required":true},"title":{"type":"string","description":"The file''s name or title."},"description":{"type":"string","description":"What the file contains."},"url":{"type":"url","label":"URL","description":"Web address"},"source_url":{"type":"url","label":"Source URL","description":"Where the file came from."},"author":{"type":"string","description":"Who made the file."},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"notes":{"type":"string","description":"Your own comments, kept apart from the file''s details."},"extracted_text":{"type":"string","description":"Text the server reads out of the file, such as document text or the words in an image."},"executable":{"type":"boolean","description":"Whether the file may be run as a program. Absent means it may not."},"size_bytes":{"type":"integer","label":"Size","description":"The size of the file in bytes, set by the server once the instance holds the file''s bytes."}},"merge_policy":{"default":"last_writer_wins"},"plural":"Web Pages","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"cc8fa2f15b03ee120a3bde10fa21521c9634493b484e969c300f39d8664fce81","id":"core.file.webpage","parent":"core.file","label":"Web Page","display_hints":{"title_field":"title","icon":"lucide:globe"}}');
INSERT INTO types VALUES('core.highlight',NULL,'Highlight',NULL,NULL,'{"description":"A passage you highlighted, with any note you added.","guidance":"**Use for**\n\n- A passage highlighted in something you keep.\n\n**Not for**\n\n- The source itself. Writing of your own is a `core.note`. A web address to come back to is a `core.bookmark`.\n\n**Body**\n\n- `text` is the passage and is required. `note` is what you add about it.\n\n**Edges**\n\n- `excerpt-of` runs from this highlight to the item the passage came from. A highlight has one source.","version":0,"fields":{"text":{"type":"string","description":"The highlighted passage, as Markdown.","required":true},"note":{"type":"string","description":"Your note on the passage."},"color":{"type":"enum","description":"The color of the highlight.","enum_values":["yellow","blue","green","pink","orange","purple"]},"locator_type":{"type":"enum","description":"How to read `start_location` and `end_location`.","enum_values":["offset","page","time","cfi","order","none"]},"start_location":{"type":"string","description":"Where the highlight starts, read as `locator_type` says."},"end_location":{"type":"string","description":"Where the highlight ends, read as `locator_type` says."}},"merge_policy":{"fields":{"note":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Highlights","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"627548fb76d2470f3c02888c60e58958a2337d6279bd817ba5f3ddb666de756b","id":"core.highlight","label":"Highlight","display_hints":{"body_field":"text","name_from_body":false,"icon":"lucide:highlighter"}}');
INSERT INTO types VALUES('core.media',NULL,'Media','title','thumbnail','{"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"description":"Something someone made that you read, watch, listen to or play, such as a film, podcast, book, article, song, show or game.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The text of the work, or a longer write-up of it."},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."}},"plural":"Media","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"535cbdbcdb621be942d5230a30f21449f30d28025947b4a798d5cee17722d36b","id":"core.media","label":"Media","display_hints":{"title_field":"title","body_field":"body","icon":"lucide:library-big"}}');
INSERT INTO types VALUES('core.media.album','core.media','Album',NULL,'thumbnail','{"description":"A music album, EP or single.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The text of the work, or a longer write-up of it."},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."},"release_type":{"type":"string","description":"The kind of release, such as album, ep or single."},"num_tracks":{"type":"integer","label":"Tracks","description":"Total track count"}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"roles":["container"],"plural":"Albums","own_roles":["container"],"provenance":{"origin":"platform","plugin":null},"revision":"97b7ddfe93e9b9e4b0c3f4493a42e7456a8d5d5b4af25f9a710db7c64f7632fa","id":"core.media.album","parent":"core.media","label":"Album","display_hints":{"icon":"lucide:disc-3"}}');
INSERT INTO types VALUES('core.media.article','core.media','Article',NULL,'thumbnail','{"description":"An article, such as a blog post or a news story.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The article text"},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."},"doi":{"type":"string","label":"DOI","description":"Digital Object Identifier (ISO 26324)"},"section":{"type":"string","description":"Section of the publication"},"word_count":{"type":"integer","label":"Words","description":"Word count"}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Articles","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"e405c5325d619b86c929f5b168d04cc03d33297c00125638e30191b50a305767","id":"core.media.article","parent":"core.media","label":"Article","display_hints":{"icon":"lucide:newspaper"}}');
INSERT INTO types VALUES('core.media.book','core.media','Book',NULL,'thumbnail','{"description":"A book, with details such as its ISBN and page count.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The text of the work, or a longer write-up of it."},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."},"isbn":{"type":"string","label":"ISBN","description":"International Standard Book Number (ISO 2108)"},"page_count":{"type":"integer","label":"Pages","description":"Number of pages"},"edition":{"type":"string","description":"Edition designation"}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Books","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"d28e7685f243e9153ca7330e98c97f09705cff563d8bb9006c28650c9c1ebfc8","id":"core.media.book","parent":"core.media","label":"Book","display_hints":{"icon":"lucide:book-open"}}');
INSERT INTO types VALUES('core.media.episode','core.media','Episode',NULL,'thumbnail','{"description":"One episode of a TV show, a podcast or another series.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The text of the work, or a longer write-up of it."},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."},"medium":{"type":"enum","description":"What kind of episode it is.","enum_values":["tv","podcast","radio","video","mixed"]},"season_number":{"type":"integer","description":"Which season, where the series has them"},"episode_number":{"type":"integer","description":"Position within the season, or within the series when unseasoned"},"duration":{"type":"number","description":"Runtime in seconds"},"media_url":{"type":"url","label":"Media URL","description":"The address of the media file itself, such as an audio file or a video stream. Unlike `url`, it is not the web page about the work."},"mime_type":{"type":"string","label":"MIME Type","description":"The MIME type of the file at `media_url`, such as audio/mpeg or video/mp4."}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Episodes","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"97903f5f14af249c012ce38d682dd090171f7564c2e9d4daca916d6f6ab61592","id":"core.media.episode","parent":"core.media","label":"Episode","display_hints":{"icon":"lucide:circle-play"}}');
INSERT INTO types VALUES('core.media.film','core.media','Film',NULL,'thumbnail','{"description":"A film.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The text of the work, or a longer write-up of it."},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."},"duration":{"type":"number","description":"Runtime in seconds"},"director":{"type":"string","description":"Primary director"},"content_rating":{"type":"string","description":"Age or content classification"},"media_url":{"type":"url","label":"Media URL","description":"The address of the media file itself, such as an audio file or a video stream. Unlike `url`, it is not the web page about the work."},"mime_type":{"type":"string","label":"MIME Type","description":"The MIME type of the file at `media_url`, such as audio/mpeg or video/mp4."}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Films","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"ed0dc964b336947847fcb07f3c016ab14ce8e0c8af89a85cf8b417ca33d643aa","id":"core.media.film","parent":"core.media","label":"Film","display_hints":{"icon":"lucide:film"}}');
INSERT INTO types VALUES('core.media.game','core.media','Game',NULL,'thumbnail','{"description":"A video game, board game or card game.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The text of the work, or a longer write-up of it."},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."},"platforms":{"type":"array","description":"What the game is played on, such as Nintendo Switch, PC or Tabletop","items_type":"string"},"min_players":{"type":"integer","label":"Minimum Players","description":"Fewest players the game supports","minimum":1},"max_players":{"type":"integer","label":"Maximum Players","description":"Most players the game supports","minimum":1}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Games","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"cb670646ab2a55e3f78706ba73fb141f7ced496e239607b66e34ead84f4132e8","id":"core.media.game","parent":"core.media","label":"Game","display_hints":{"icon":"lucide:gamepad-2"}}');
INSERT INTO types VALUES('core.media.series','core.media','Series',NULL,'thumbnail','{"roles":["container"],"description":"A TV show, podcast, radio serial or video series that is made of episodes.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The text of the work, or a longer write-up of it."},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."},"medium":{"type":"enum","description":"What kind of series it is.","enum_values":["tv","podcast","radio","video","mixed"]},"status":{"type":"enum","description":"Whether the series is still producing new episodes.","enum_values":["ongoing","ended","canceled"]}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Series","own_roles":["container"],"provenance":{"origin":"platform","plugin":null},"revision":"89ec449a9509f23b893028dccadab2fada75a093165bc3512a284c1056f95a0c","id":"core.media.series","parent":"core.media","label":"Series","display_hints":{"icon":"lucide:tv"}}');
INSERT INTO types VALUES('core.media.song','core.media','Song',NULL,'thumbnail','{"description":"A song.","version":0,"fields":{"title":{"type":"string","description":"The name of the work.","required":true},"body":{"type":"string","description":"The text of the work, or a longer write-up of it."},"author":{"type":"string","description":"Who made the work."},"url":{"type":"url","label":"URL","description":"Web address"},"description":{"type":"string","description":"A short summary or blurb."},"publisher":{"type":"string","description":"Who published the work."},"published_at":{"type":"datetime","label":"Published","description":"When originally published or released"},"image_url":{"type":"url","label":"Image URL","description":"Cover art, poster, or thumbnail"},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"progress":{"type":"status","description":"Where you are with the work, such as whether you have started or finished it.","status_values":[{"value":"planned","group":"not_started"},{"value":"started","group":"in_progress"},{"value":"finished","group":"completed"},{"value":"abandoned","group":"canceled"}]},"rating":{"type":"integer","description":"Your overall view of the work, from 1 (lowest) to 5 (highest).","minimum":1,"maximum":5},"notes":{"type":"string","description":"Your own comments, kept apart from the work''s details."},"thumbnail":{"type":"thumbnail","description":"A small preview of the work, supplied by whoever saved it."},"duration":{"type":"number","description":"Track length in seconds"},"isrc":{"type":"string","label":"ISRC","description":"International Standard Recording Code (ISO 3901)"},"album":{"type":"string","description":"Containing album name"},"track_number":{"type":"integer","description":"Position within the album"},"media_url":{"type":"url","label":"Media URL","description":"The address of the media file itself, such as an audio file or a video stream. Unlike `url`, it is not the web page about the work."},"mime_type":{"type":"string","label":"MIME Type","description":"The MIME type of the file at `media_url`, such as audio/mpeg or video/mp4."}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Songs","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"b00fbc8e6af8c45cb064e4697c30e0b330e7b7ca4a7ef7f4fb97857b6cbd663a","id":"core.media.song","parent":"core.media","label":"Song","display_hints":{"icon":"lucide:audio-lines"}}');
INSERT INTO types VALUES('core.message',NULL,'Message',NULL,NULL,'{"description":"A message you sent or received, such as a text or a chat message.","version":0,"fields":{"body":{"type":"string","description":"The text of the message."},"from":{"type":"string","description":"Who sent the message, such as a phone number, an email address or a handle.","required":true},"to":{"type":"array","description":"Who received the message, written the same way as `from`.","items_type":"string"}},"merge_policy":{"fields":{"body":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Messages","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"1a14aa20aca9c6632c5ece779edae5778d2bcd7546db43f040b5c16f8ea11a5a","id":"core.message","label":"Message","display_hints":{"body_field":"body","icon":"lucide:message-square"}}');
INSERT INTO types VALUES('core.note',NULL,'Note','title',NULL,'{"description":"Text you wrote, such as a thought, a meeting note or a list.","guidance":"**Use for**\n\n- A thought, a meeting note, or other writing that belongs together.\n\n**Not for**\n\n- A list of separate things to keep. A reading list is a `core.collection`, and each book or link is its own item linked with `in-collection`.\n- Several unrelated files or documents as one note. Each file is a `core.file`.\n- Something to do. That is a `core.task`.\n- A web address to come back to. That is a `core.bookmark`.\n\n**Body**\n\n- `body` is the note. `title` is its heading. `notes` holds your own comments, apart from the note.\n\n**Edges**\n\n- `in-collection` runs from this note to the `core.collection` it belongs to.","version":0,"fields":{"body":{"type":"string","description":"The text of the note."},"title":{"type":"string","description":"The note''s heading."},"language":{"type":"string","description":"BCP 47 language code","format":"bcp47"},"notes":{"type":"string","description":"Your own comments, kept apart from the note''s text."}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Notes","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"14def4d80eb6790bf5efc35ce324ea619809e8b68f900db10da13e2a79869cc6","id":"core.note","label":"Note","display_hints":{"title_field":"title","body_field":"body","icon":"lucide:sticky-note"}}');
INSERT INTO types VALUES('core.table',NULL,'Table','title',NULL,'{"description":"A table you keep by hand, such as a budget, a reading log or a list of contacts, with the columns you choose.","version":0,"fields":{"title":{"type":"string","description":"The name of the table.","required":true},"description":{"type":"string","description":"What the table is for."},"columns":{"type":"object","description":"The table''s columns, by name. A column has a `type` and may have a `label`, `description`, `required`, `enum_values`, `format`, `max_length`, `minimum`, `maximum`, `type_constraints`, `adds_up` and `searchable`, as a column a type declares does.","required":true}},"merge_policy":{"default":"last_writer_wins"},"plural":"Tables","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"39c154a5cd680c1ecb90ac888c074d0cafdd0c2f4b1e532ed924246c1b946db1","id":"core.table","label":"Table","display_hints":{"title_field":"title","body_field":"description","icon":"lucide:table"}}');
INSERT INTO types VALUES('core.task',NULL,'Task','title',NULL,'{"description":"Something you need to do, such as booking flights or sending an invoice.","guidance":"**Use for**\n\n- Something to do.\n\n**Not for**\n\n- Notes about the work. Those are a `core.note`. When saving that note, `about` names the task.\n\n**Body**\n\n- `title` is what needs doing. `status` is `not_started`, `in_progress`, `completed`, or `canceled`. `due_at` is when it is due.\n\n**Edges**\n\n- `about` runs from this task to the item the work is about.","version":0,"fields":{"title":{"type":"string","description":"What needs doing.","required":true},"description":{"type":"string","description":"A line or two of context."},"body":{"type":"string","description":"The full details, as long as you need."},"due_at":{"type":"datetime","label":"Due","description":"When the task is due."},"starts_at":{"type":"datetime","label":"Starts","description":"When you plan to start the task."},"completed_at":{"type":"datetime","label":"Completed","description":"When you finished the task."},"status":{"type":"status","description":"Where the task stands","status_values":[{"value":"not_started","group":"not_started"},{"value":"in_progress","group":"in_progress"},{"value":"completed","group":"completed"},{"value":"canceled","group":"canceled"}]},"priority":{"type":"enum","description":"How important the task is.","enum_values":["low","medium","high","urgent"]},"place":{"type":"string","description":"Where the task is done."},"precision":{"type":"enum","description":"How much of the task''s date is known, such as only the year or the month.","enum_values":["year","month","day","time"]},"url":{"type":"url","label":"URL","description":"A web page related to the task."},"assignees":{"type":"array","description":"The people the task is assigned to, one entry each. An entry has a name, an email or both.","items_type":"object","items_fields":{"name":{"type":"string","description":"The assignee''s name as the source gives it, such as a login"},"email":{"type":"email","description":"The assignee''s email address"}}},"notes":{"type":"string","description":"Your own comments, kept apart from the task''s details."},"recurrence":{"type":"array","description":"RFC 5545 recurrence lines (RRULE, RDATE, EXDATE) that make the task repeat, counted from `due_at` or, without one, from `starts_at`.","items_type":"string"}},"merge_policy":{"fields":{"body":"keep_both_copies","notes":"keep_both_copies"},"default":"last_writer_wins"},"plural":"Tasks","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"dd2c318bccb51babed2465ef8e811e08f73e66ff0c9fa9adea19bf7666e7cbf8","id":"core.task","label":"Task","display_hints":{"title_field":"title","body_field":"body","icon":"lucide:square-check-big"}}');
INSERT INTO types VALUES('system.connection',NULL,'Connection',NULL,NULL,'{"description":"An app you signed in to Marfa, with the access you gave it and when it last used it.","version":0,"fields":{"kind":{"type":"enum","description":"The kind of connection.","required":true,"enum_values":["app"]},"client_id":{"type":"string","description":"The app''s OAuth client ID."},"name":{"type":"string","description":"Your own name for this app''s sign-in. Without one, the app''s registered name is used."},"scopes":{"type":"array","description":"The scopes you granted the app.","items_type":"string"},"status":{"type":"enum","description":"Whether the sign-in is active or revoked.","required":true,"enum_values":["active","revoked"]},"granted_at":{"type":"datetime","description":"When you approved the app.","required":true},"last_used_at":{"type":"datetime","description":"When the app last used the sign-in successfully."},"revoked_at":{"type":"datetime","description":"When you revoked the sign-in, if you did."}},"plural":"Connections","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"a1a702189bb78050aa888db3df8df0cb44a58eaf78ee49a65fb742d6566589a4","id":"system.connection","label":"Connection"}');
INSERT INTO types VALUES('system.folder',NULL,'Folder',NULL,NULL,'{"description":"A folder kept in sync with Marfa, with which items it holds and how new files are filed, shared by every machine that uses it.","version":0,"fields":{"title":{"type":"string","description":"The folder''s name.","required":true},"query":{"type":"object","description":"Which items the folder holds, chosen by type, tier, state, a filter or a position under an item."},"defaults":{"type":"object","description":"What a new file gets where its frontmatter leaves a blank: type, tier, properties, tags and edges. It is never applied to an edited file."},"include":{"type":"array","description":"Paths the folder takes, as gitignore patterns relative to its root. Empty takes every path.","items_type":"string"},"ignore":{"type":"array","description":"Paths the folder leaves alone, as gitignore patterns relative to its root. It wins over `include`.","items_type":"string"},"first_placement":{"type":"object","description":"Where a new item of a type made elsewhere first appears: a map from type to a directory under the folder''s root."},"removal_threshold":{"type":"object","description":"Removals pause above both `files` and `fraction` of bound files, or above `ceiling` alone. Defaults are 10, 0.25 and 100. Each pass is judged separately."},"full_pass_interval_seconds":{"type":"integer","description":"Seconds between the watch''s passes that read every file in the folder, from 60 to 86400. Defaults to 600."},"addition_threshold":{"type":"object","description":"When new files pause for confirmation: a scan that would add more than `files` files and more than `fraction` of the folder''s files. Defaults to 50 and 0.25."},"outside_query":{"type":"enum","description":"What the folder does with a new file its query would not hold: send it and keep it flagged unmatched, or hold it on disk, not sent. Defaults to send.","enum_values":["send","hold"]},"revoked_at":{"type":"datetime","description":"When the folder was revoked."}},"plural":"Folders","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"2ef0c9d8677c65a061b0d2088a396f6c0b9163ef438a1f8e6fcaaf707908e9c0","id":"system.folder","label":"Folder"}');
INSERT INTO types VALUES('system.view',NULL,'View',NULL,NULL,'{"description":"A saved list of items, with the order and grouping you chose, shared by every app.","version":0,"fields":{"title":{"type":"string","description":"The view''s name.","required":true},"query":{"type":"object","description":"Which items the view lists, chosen by type, tier, state, a filter or a position under an item."},"sort":{"type":"array","description":"The keys the view sorts by, first key first. Each has a `by` field and a `direction`, `asc` or `desc`.","items_type":"object"},"group":{"type":"object","description":"How the view groups its items: by a field, an edge, `source` or `status_group`, optionally in day, week, month or year buckets or by presence (whether a value is set), with the group order and any hidden groups."}},"plural":"Views","own_roles":[],"provenance":{"origin":"platform","plugin":null},"revision":"efd6dd364b1d1fc67cc240f9ab24c608c3dd1bfca50d79600bf4523263f5fe18","id":"system.view","label":"View"}');
CREATE TABLE edge_types (
  id TEXT PRIMARY KEY,
  json TEXT NOT NULL
);
INSERT INTO edge_types VALUES('about','{"id":"about","label":"About","reverse_label":"Subject Of","description":"Runs from the item to what it is about. When saving an item, about names that subject.","cardinality":"many-to-many","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"orphan","written_from":"from","property_schema":{},"shipped":true,"acyclic":false,"flat":false}');
INSERT INTO edge_types VALUES('attached-to','{"id":"attached-to","label":"Attached To","reverse_label":"Attachments","description":"Runs from the attachment to the item it belongs to. When saving an attachment, attached-to names that item.","cardinality":"many-to-many","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"with-hosts","reverse_name":"has-attachment","written_from":"from","property_schema":{"position":{"type":"number","description":"Where the attachment comes among the item''s attachments, such as the page number of a scan."}},"shipped":true,"acyclic":false,"flat":false}');
INSERT INTO edge_types VALUES('comments-on','{"id":"comments-on","label":"Comment On","reverse_label":"Comments","description":"Runs from the comment to the item it comments on. When saving a comment, comments-on names that item. A comment has one subject.","cardinality":"many-to-one","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"with-hosts","written_from":"from","property_schema":{},"shipped":true,"acyclic":false,"flat":false}');
INSERT INTO edge_types VALUES('derived-from','{"id":"derived-from","label":"Derived From","reverse_label":"Basis For","description":"Runs from the derived item to its source. When saving an item, derived-from names that source.","cardinality":"many-to-many","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"orphan","written_from":"from","property_schema":{},"shipped":true,"acyclic":false,"flat":false}');
INSERT INTO edge_types VALUES('excerpt-of','{"id":"excerpt-of","label":"Excerpt From","reverse_label":"Excerpts","description":"Runs from the excerpt to the item it was taken from. When saving a highlight or quote, excerpt-of names that item. An excerpt has one source.","cardinality":"many-to-one","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"orphan","written_from":"from","property_schema":{},"shipped":true,"acyclic":false,"flat":false}');
INSERT INTO edge_types VALUES('in-collection','{"id":"in-collection","label":"In Collection","reverse_label":"Contents","description":"Runs from the member to its container, such as a collection, a series or an album. When saving a member, in-collection names the container. A container does not nest inside another.","cardinality":"many-to-many","from_type_constraints":["*"],"to_type_constraints":["role:container"],"cascade_on_delete":"orphan","written_from":"from","property_schema":{"position":{"type":"number","description":"Where the item comes among the container''s members."}},"shipped":true,"acyclic":false,"flat":true}');
INSERT INTO edge_types VALUES('in-folder','{"id":"in-folder","label":"In Folder","reverse_label":"Folder Contents","description":"Runs from the item to the system.folder its file sits in. Saving an item cannot set this edge, because the edge needs the file''s path.","cardinality":"many-to-many","from_type_constraints":["*"],"to_type_constraints":["system.folder"],"cascade_on_delete":"orphan","written_from":"none","property_schema":{"path":{"type":"string","description":"The file''s path from the folder''s root."},"form":{"type":"object","description":"How the file writes its frontmatter: its keys in order and each value''s style, with no values."}},"shipped":true,"acyclic":false,"flat":false}');
INSERT INTO edge_types VALUES('in-thread','{"id":"in-thread","label":"In Thread","reverse_label":"Messages","description":"Runs from the message to its thread. When saving a message, in-thread names the thread. A message has one thread.","cardinality":"many-to-one","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"orphan","written_from":"from","property_schema":{"position":{"type":"number","description":"Where the message comes in the thread."}},"shipped":true,"acyclic":false,"flat":false}');
INSERT INTO edge_types VALUES('parent-of','{"id":"parent-of","label":"Children","reverse_label":"Parent","description":"Runs from the parent to the child. Each child has one parent. When saving an item, parent-of names its children. To give this item a parent, save the parent and name this item.","cardinality":"one-to-many","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"cascade","reverse_name":"child-of","written_from":"to","property_schema":{},"shipped":true,"acyclic":true,"flat":false}');
INSERT INTO edge_types VALUES('references','{"id":"references","label":"References","reverse_label":"Referenced By","description":"Runs from the item to the item it mentions. When saving an item, references names what it mentions.","cardinality":"many-to-many","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"orphan","written_from":"from","property_schema":{},"shipped":true,"acyclic":false,"flat":false}');
INSERT INTO edge_types VALUES('supersedes','{"id":"supersedes","label":"Supersedes","reverse_label":"Superseded By","description":"Runs from the newer item to the item it replaces. Each end holds one item. When saving the current item, supersedes names the one it replaces.","cardinality":"one-to-one","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"orphan","written_from":"from","property_schema":{},"shipped":true,"acyclic":true,"flat":false}');
CREATE TABLE items (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  type TEXT NOT NULL,
  state TEXT NOT NULL,
  tier TEXT,
  version INTEGER NOT NULL,
  schema_version INTEGER NOT NULL,
  source TEXT NOT NULL,
  source_id TEXT,
  occurred_at TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  properties TEXT NOT NULL,
  capture_latitude REAL,
  capture_longitude REAL,
  trashed_at TEXT,
  read_only INTEGER NOT NULL DEFAULT 0
);
INSERT INTO items VALUES(1,'01a2305a-87a1-71dc-a222-17fac4d51cc1','core.note','active','library',1,0,'store-fixture',NULL,'2026-12-01T06:46:09.057Z','2026-12-01T06:46:09.057Z','2026-12-01T06:46:09.057Z','{"body":"delta body","title":"delta blocked"}',NULL,NULL,NULL,0);
INSERT INTO items VALUES(2,'01a2305a-878f-73d9-87d6-6e2ca71c6870','core.note','active','library',1,0,'store-fixture',NULL,'2026-12-01T06:46:09.039Z','2026-12-01T06:46:09.039Z','2026-12-01T06:46:09.039Z','{"body":"charlie body","title":"charlie"}',NULL,NULL,NULL,0);
INSERT INTO items VALUES(3,'01a2305a-877d-76f7-865e-b1ffee3ea9b5','core.note','active','library',3,0,'store-fixture',NULL,'2026-12-01T06:46:09.021Z','2026-12-01T06:46:09.021Z','2026-12-01T06:46:09.266Z','{"body":"bravo on the server body","title":"bravo on the device"}',NULL,NULL,NULL,0);
INSERT INTO items VALUES(4,'01a2305a-876c-7323-b1fe-c1e9ed037700','core.note','trashed','library',1,0,'store-fixture',NULL,'2026-12-01T06:46:09.004Z','2026-12-01T06:46:09.004Z','2026-12-01T06:46:09.004Z','{"body":"alpha body","title":"alpha waiting"}',NULL,NULL,'2026-12-01T06:46:09.476Z',0);
INSERT INTO items VALUES(5,'01a2305a-87ed-7052-92a4-2ca027f66752','core.note','active','library',1,0,'store-fixture',NULL,'2026-12-01T06:46:09.258Z','2026-12-01T06:46:09.258Z','2026-12-01T06:46:09.258Z','{"body":"accepted body","title":"accepted"}',NULL,NULL,NULL,0);
INSERT INTO items VALUES(6,'01a2305a-88df-7603-957d-325b3fbbb6b9','core.note','active','library',0,1,'device','waiting-key','2026-12-01T06:46:09.375Z','2026-12-01T06:46:09.375Z','2026-12-01T06:46:09.375Z','{"body":"waiting body","title":"waiting"}',NULL,NULL,NULL,0);
CREATE TABLE edges (
  id TEXT PRIMARY KEY,
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  edge_type TEXT NOT NULL,
  properties TEXT NOT NULL,
  version INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
INSERT INTO edges VALUES('01a2305a-8927-72c2-a9fd-8bec01c7f871','01a2305a-88df-7603-957d-325b3fbbb6b9','01a2305a-876c-7323-b1fe-c1e9ed037700','about','{}',0,'2026-12-01T06:46:09.447Z','2026-12-01T06:46:09.447Z');
CREATE TABLE tags (
  item_id TEXT NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  tag TEXT NOT NULL,
  position INTEGER NOT NULL,
  PRIMARY KEY (item_id, tag)
) WITHOUT ROWID;
INSERT INTO tags VALUES('01a2305a-876c-7323-b1fe-c1e9ed037700','waiting-tag',0);
INSERT INTO tags VALUES('01a2305a-88df-7603-957d-325b3fbbb6b9','waiting-tag',0);
CREATE TABLE beneath (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  row TEXT NOT NULL,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;
INSERT INTO beneath VALUES('item','01a2305a-876c-7323-b1fe-c1e9ed037700','{"id":"01a2305a-876c-7323-b1fe-c1e9ed037700","type":"core.note","properties":{"body":"alpha body","title":"alpha"},"state":"active","tier":"library","version":1,"schema_version":0,"source":"store-fixture","source_id":null,"occurred_at":"2026-12-01T06:46:09.004Z","created_at":"2026-12-01T06:46:09.004Z","updated_at":"2026-12-01T06:46:09.004Z","capture_latitude":null,"capture_longitude":null,"trashed_at":null,"read_only":false,"tags":[]}');
INSERT INTO beneath VALUES('item','01a2305a-87a1-71dc-a222-17fac4d51cc1','{"id":"01a2305a-87a1-71dc-a222-17fac4d51cc1","type":"core.note","properties":{"body":"delta body","title":"delta"},"state":"active","tier":"library","version":1,"schema_version":0,"source":"store-fixture","source_id":null,"occurred_at":"2026-12-01T06:46:09.057Z","created_at":"2026-12-01T06:46:09.057Z","updated_at":"2026-12-01T06:46:09.057Z","capture_latitude":null,"capture_longitude":null,"trashed_at":null,"read_only":false,"tags":[]}');
CREATE TABLE beneath_reach (
  id TEXT PRIMARY KEY
) WITHOUT ROWID;
CREATE TABLE read_backs (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  -- An edge is read through its source's listing of its type.
  from_id TEXT,
  edge_type TEXT,
  -- Whether a refused write owed here was a move, which lets the row go
  -- where the read lands outside the slice.
  moved INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;
CREATE TABLE answer_receipts (
  write_id TEXT PRIMARY KEY,
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  -- Null for an edge removed, which the answer names no version for, and
  -- for a row found missing.
  version INTEGER,
  -- The server's time on the row the answer named, or for a removal on the
  -- row the read after it found in the bin, then on the event that showed
  -- it. Null where none has been seen.
  updated_at TEXT,
  removal INTEGER NOT NULL CHECK (removal IN (0, 1)),
  -- Milliseconds on the store's clock.
  answered_at INTEGER NOT NULL,
  seen INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1))
) WITHOUT ROWID;
INSERT INTO answer_receipts VALUES('01a2305a-87ed-7052-92a4-2ca23595a2b6','item','01a2305a-87ed-7052-92a4-2ca027f66752',1,'2026-12-01T06:46:09.258Z',0,1796107569264,0);
INSERT INTO answer_receipts VALUES('01a2305a-8816-7168-8e70-7c375bacb584','item','01a2305a-877d-76f7-865e-b1ffee3ea9b5',3,'2026-12-01T06:46:09.266Z',0,1796107569272,0);
INSERT INTO answer_receipts VALUES('missing item 01a2305a-878f-73d9-87d6-6e2ca71c6870','item','01a2305a-878f-73d9-87d6-6e2ca71c6870',NULL,NULL,0,1796107569281,0);
CREATE TABLE event_anchor (
  only INTEGER PRIMARY KEY CHECK (only = 1),
  id INTEGER NOT NULL,
  print TEXT NOT NULL
);
CREATE TABLE held_back (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  row TEXT NOT NULL,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;
CREATE TABLE row_receipts (
  write_id TEXT NOT NULL,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  batch TEXT NOT NULL,
  at TEXT NOT NULL,
  removal INTEGER NOT NULL CHECK (removal IN (0, 1)),
  -- Milliseconds on the store's clock.
  answered_at INTEGER NOT NULL,
  seen INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1)),
  PRIMARY KEY (write_id, id)
) WITHOUT ROWID;
CREATE TABLE held_rows (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT NOT NULL,
  withheld TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;
CREATE TABLE held_tables (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  restored INTEGER NOT NULL CHECK (restored IN (0, 1)),
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;
CREATE TABLE pins (
  item_id TEXT PRIMARY KEY
) WITHOUT ROWID;
CREATE TABLE table_choices (
  type TEXT NOT NULL,
  name TEXT NOT NULL,
  PRIMARY KEY (type, name)
) WITHOUT ROWID;
CREATE TABLE item_tables (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('owed', 'filling', 'whole', 'online')),
  cursor TEXT,
  -- What `table_rows` holds of it, so the cap is judged without a scan.
  rows INTEGER NOT NULL DEFAULT 0,
  bytes INTEGER NOT NULL DEFAULT 0,
  -- Detects row changes that leave the row count and byte size unchanged.
  revision INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;
CREATE TABLE table_changes (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  seq INTEGER NOT NULL,
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;
CREATE TABLE table_rows (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT NOT NULL,
  withheld TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;
CREATE TABLE row_refs (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  row_id TEXT NOT NULL,
  target TEXT NOT NULL,
  PRIMARY KEY (item_id, name, row_id, target)
) WITHOUT ROWID;
CREATE TABLE rows_reread (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  answer TEXT,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;
CREATE TABLE rows_laid (
  write_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  ops TEXT NOT NULL,
  at TEXT NOT NULL,
  batch TEXT,
  PRIMARY KEY (write_id, id)
) WITHOUT ROWID;
CREATE TABLE rows_beneath (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT,
  withheld TEXT,
  updated_at TEXT,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;
CREATE TABLE rows_dirty (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;
CREATE TABLE rows_seen (
  batch TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE rows_seen_beneath (
  batch TEXT NOT NULL,
  id TEXT NOT NULL,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  body TEXT,
  withheld TEXT,
  updated_at TEXT,
  -- Counts up per row, so the oldest goes first past the bound.
  seq INTEGER NOT NULL,
  PRIMARY KEY (batch, id)
) WITHOUT ROWID;
PRAGMA writable_schema=ON;
INSERT INTO sqlite_schema(type,name,tbl_name,rootpage,sql)VALUES('table','items_fts','items_fts',0,'CREATE VIRTUAL TABLE items_fts USING fts5 (
  title,
  body,
  description,
  name,
  extra,
  tags,
  tokenize = ''porter unicode61''
)');
CREATE TABLE IF NOT EXISTS 'items_fts_data'(id INTEGER PRIMARY KEY, block BLOB);
INSERT INTO items_fts_data VALUES(1,x'05090d00000002');
INSERT INTO items_fts_data VALUES(10,x'00000000010d0d000d0101010201010301010401010501010601010701010801010901010a01010b01010c01010d0101');
INSERT INTO items_fts_data VALUES(137438953473,x'000000520630616c7068610408020101020104626f6469010601010301060101030106010103010601010302047261766f0308020101020106636861726c69020802010102010564656c7461010802010102040d1a0c0e');
INSERT INTO items_fts_data VALUES(274877906945,x'0000001d07306163636570740508020101020104626f64690506010103040e');
INSERT INTO items_fts_data VALUES(412316860417,x'000000340530626f6469030701010302047261766f0309020101020105646576696303020501026f6e0302030103746865030204040b0c0a07');
INSERT INTO items_fts_data VALUES(549755813889,x'000000360530626f646902070101030106636861726c690209020101020105646576696302020501026f6e0202030103746865020204040b0e0a07');
INSERT INTO items_fts_data VALUES(687194767361,x'0000001d07306163636570740509020101020104626f64690507010103040e');
INSERT INTO items_fts_data VALUES(824633720833,x'000000310530626f6469030701010302047261766f03090201010201056465766963030101026f6e030101037468650301040b0c0906');
INSERT INTO items_fts_data VALUES(962072674305,x'000000470530626f6469030701010602047261766f0309020101020105646576696303020501026f6e030803010103010673657276657203060101050103746865030804010104040b0c0a0a0d');
INSERT INTO items_fts_data VALUES(1099511627777,x'000000330530626f646902070101030106636861726c6902090201010201056465766963020101026f6e020101037468650201040b0e0906');
INSERT INTO items_fts_data VALUES(1236950581249,x'000000250630626c6f636b01020302036f64690107010103010564656c7461010902010102040a0a');
INSERT INTO items_fts_data VALUES(1374389534721,x'000000280530626f6469060601010301037461670606010503010477616974060e02010102010502040b0a');
INSERT INTO items_fts_data VALUES(1511828488193,x'000000250630616c7068610409020101020104626f64690407010103010477616974040203040d0b');
INSERT INTO items_fts_data VALUES(1649267441665,x'000000320630616c7068610409020101020104626f6469040701010301037461670406010503010477616974040903010502040d0b0a');
INSERT INTO items_fts_data VALUES(1786706395137,x'000000240630616c70686104010104626f6469040101037461670401010477616974040104090807');
CREATE TABLE IF NOT EXISTS 'items_fts_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;
INSERT INTO items_fts_idx VALUES(1,x'',2);
INSERT INTO items_fts_idx VALUES(2,x'',2);
INSERT INTO items_fts_idx VALUES(3,x'',2);
INSERT INTO items_fts_idx VALUES(4,x'',2);
INSERT INTO items_fts_idx VALUES(5,x'',2);
INSERT INTO items_fts_idx VALUES(6,x'',2);
INSERT INTO items_fts_idx VALUES(7,x'',2);
INSERT INTO items_fts_idx VALUES(8,x'',2);
INSERT INTO items_fts_idx VALUES(9,x'',2);
INSERT INTO items_fts_idx VALUES(10,x'',2);
INSERT INTO items_fts_idx VALUES(11,x'',2);
INSERT INTO items_fts_idx VALUES(12,x'',2);
INSERT INTO items_fts_idx VALUES(13,x'',2);
CREATE TABLE IF NOT EXISTS 'items_fts_content'(id INTEGER PRIMARY KEY, c0, c1, c2, c3, c4, c5);
INSERT INTO items_fts_content VALUES(1,'delta blocked','delta body','','','','');
INSERT INTO items_fts_content VALUES(2,'charlie','charlie body','','','','');
INSERT INTO items_fts_content VALUES(3,'bravo on the device','bravo on the server body','','','','');
INSERT INTO items_fts_content VALUES(5,'accepted','accepted body','','','','');
INSERT INTO items_fts_content VALUES(6,'waiting','waiting body','','','','waiting-tag');
CREATE TABLE IF NOT EXISTS 'items_fts_docsize'(id INTEGER PRIMARY KEY, sz BLOB);
INSERT INTO items_fts_docsize VALUES(1,x'020200000000');
INSERT INTO items_fts_docsize VALUES(2,x'010200000000');
INSERT INTO items_fts_docsize VALUES(3,x'040500000000');
INSERT INTO items_fts_docsize VALUES(5,x'010200000000');
INSERT INTO items_fts_docsize VALUES(6,x'010200000002');
CREATE TABLE IF NOT EXISTS 'items_fts_config'(k PRIMARY KEY, v) WITHOUT ROWID;
INSERT INTO items_fts_config VALUES('version',4);
CREATE TABLE declared_types (
  id TEXT PRIMARY KEY,
  json TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE queue (
  -- Send order. A timestamp would tie under a fast caller.
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  -- The `CHECK`s on this table are here because the file outlives every
  -- process that writes it, so two builds cannot disagree about a store.
  kind TEXT NOT NULL CHECK (
    kind IN (
      'create_item',
      'update_item',
      'delete_item',
      'restore_item',
      'transition_item',
      'create_edge',
      'update_edge',
      'delete_edge',
      'replace_tags',
      'add_tag',
      'remove_tag',
      'write_extension',
      'delete_extension',
      'upload_blob',
      'write_rows',
      'undo_rows'
    )
  ),
  -- An edge write names both endpoints too: an edge create can wait on two
  -- unanswered local creates, which a single subject cannot say.
  item_id TEXT,
  to_id TEXT,
  edge_id TEXT,
  -- Also in `payload`; columns so outstanding writes can be looked up by them.
  namespace TEXT,
  tag TEXT,
  blob TEXT,
  -- The table a row write or an undo names.
  row_table TEXT,
  -- The write whose batch this one went in, while the queue holds that write;
  -- cleared only where the server is known to have taken none of the batch.
  batched_with TEXT,
  base_version INTEGER,
  -- `UNIQUE` because the server answers a reused key from the first write's
  -- record: a duplicate would be silently discarded and reported as accepted.
  idempotency_key TEXT NOT NULL UNIQUE,
  -- Kept so a late answer under a spent key is recognized rather than read as
  -- an answer to the attempt under the fresh one.
  spent_keys TEXT,
  payload TEXT NOT NULL,
  -- Tells a refusal the server gave (terminal) from one the drain gave a row
  -- that never went out (releasable without writing twice). `depends_on`
  -- cannot: a server-refused row may carry one too.
  sent INTEGER NOT NULL DEFAULT 0,
  -- A JSON array of queue ids, not a foreign key: `ON DELETE SET NULL` would
  -- let clearing an answered create silently release its waiters, and
  -- `RESTRICT` would refuse a caller clearing their own answered rows. Release
  -- is the drain's decision from the verdicts.
  depends_on TEXT,
  -- Ordering only, apart from `depends_on` because a refusal of the write
  -- ahead is not a refusal of this one.
  follows TEXT,
  -- `{"properties": {...}}`: the copy's values this edit was made against.
  -- The copy cannot say afterwards, because it lays this edit over the row.
  read TEXT,
  verdict TEXT CHECK (
    verdict IS NULL
    OR verdict IN ('accepted', 'merged', 'conflicted', 'refused', 'blocked', 'dead')
  ),
  -- A blocked reason under `blocked`, the server's refusal code verbatim under
  -- `refused`. Not constrained, because the server's codes are an open set;
  -- the blocked reasons are checked when the row is read.
  reason TEXT,
  answer TEXT,
  conflicted_copy_id TEXT,
  -- A JSON array of `{"row", "column"}`: what a `conflicted` row write replaced unseen.
  conflicts TEXT,
  -- A release must reset this to zero: a released row refused again would
  -- break the `CHECK` and abort its transaction rather than go `dead`.
  refusals INTEGER NOT NULL DEFAULT 0 CHECK (refusals BETWEEN 0 AND 5),
  -- The drains in a row in which this write met an environmental failure. Not
  -- a refusal count: it is never held against the ceiling. An answer that is
  -- not an environmental failure, and every release, set it back to zero; a
  -- `429` leaves it as it was.
  environmental_streak INTEGER NOT NULL DEFAULT 0 CHECK (environmental_streak >= 0),
  -- When the current streak began, in milliseconds on the store's clock: the
  -- first failure of the run. Null while the streak is zero. A write is asked
  -- about only when this is five minutes back or more.
  environmental_since INTEGER,
  -- When the latest failure of the streak was met, on the same clock. A
  -- failure more than fifteen minutes after it, or after a time the clock has
  -- not reached, begins a new run instead of adding to this one.
  environmental_last INTEGER,
  -- A JSON `{"status": ..., "text": ...}`: the last answer the server gave the
  -- write that was no answer to it, a `429` included, `status` null where
  -- nothing answered and `text` null where the body was not text. A failure
  -- that was not the write's own, such as a credential renewal that failed,
  -- leaves it as it was.
  last_failure TEXT,
  -- The number of the write's last send: one past the highest number any write
  -- holds, taken when it is sent. Null for a write never sent. A drain tests a
  -- stuck write with the write sent least recently, the lowest number, a null
  -- first. A number rather than a time, so a clock set back reorders nothing.
  last_sent_seq INTEGER,
  queued_at TEXT NOT NULL,
  answered_at TEXT
);
INSERT INTO queue VALUES(1,'01a2305a-87ed-7052-92a4-2ca23595a2b6','create_item','01a2305a-87ed-7052-92a4-2ca027f66752',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,'01a2305a-87ed-7052-92a4-2ca3d25741ce',NULL,'{"id":"01a2305a-87ed-7052-92a4-2ca027f66752","type":"core.note","properties":{"body":"accepted body","title":"accepted"},"tier":"library"}',1,NULL,NULL,NULL,'accepted',NULL,'{"item":{"id":"01a2305a-87ed-7052-92a4-2ca027f66752","type":"core.note","state":"active","tier":"library","created_at":"2026-12-01T06:46:09.258Z","updated_at":"2026-12-01T06:46:09.258Z","last_activity_at":"2026-12-01T06:46:09.258Z","occurred_at":"2026-12-01T06:46:09.258Z","source":"store-fixture","version":1,"schema_version":0,"trashed_at":null,"read_only":false,"web_url":"http://localhost:47319/i/01a2305a-87ed-7052-92a4-2ca027f66752","app_url":"marfa://01a2305a-855c-70de-94db-c3fee69a784b/01a2305a-87ed-7052-92a4-2ca027f66752","properties":{"body":"accepted body","title":"accepted"},"edges":{}},"metadata":{"item_id":"01a2305a-87ed-7052-92a4-2ca027f66752","tags":[],"extensions":{}}}',NULL,NULL,0,0,NULL,NULL,NULL,1,'2026-12-01T06:46:09.133Z','2026-12-01T06:46:09.264Z');
INSERT INTO queue VALUES(2,'01a2305a-8816-7168-8e70-7c375bacb584','update_item','01a2305a-877d-76f7-865e-b1ffee3ea9b5',NULL,NULL,NULL,NULL,NULL,NULL,NULL,1,'01a2305a-8816-7168-8e70-7c38ee87eb97',NULL,'{"properties":{"title":"bravo on the device"},"version":1}',1,NULL,NULL,'{"properties":{"title":"bravo"}}','merged',NULL,'{"item":{"id":"01a2305a-877d-76f7-865e-b1ffee3ea9b5","type":"core.note","state":"active","tier":"library","created_at":"2026-12-01T06:46:09.021Z","updated_at":"2026-12-01T06:46:09.266Z","last_activity_at":"2026-12-01T06:46:09.266Z","occurred_at":"2026-12-01T06:46:09.021Z","source":"store-fixture","version":3,"schema_version":0,"trashed_at":null,"read_only":false,"web_url":"http://localhost:47319/i/01a2305a-877d-76f7-865e-b1ffee3ea9b5","app_url":"marfa://01a2305a-855c-70de-94db-c3fee69a784b/01a2305a-877d-76f7-865e-b1ffee3ea9b5","properties":{"body":"bravo on the server body","title":"bravo on the device"},"edges":{}},"metadata":{"item_id":"01a2305a-877d-76f7-865e-b1ffee3ea9b5","tags":[],"extensions":{}},"conflict_resolution":{"fields":["title"],"strategy":{"title":"last_writer_wins"}}}',NULL,NULL,0,0,NULL,NULL,NULL,2,'2026-12-01T06:46:09.174Z','2026-12-01T06:46:09.272Z');
INSERT INTO queue VALUES(3,'01a2305a-8848-711f-b0de-5db7d13736a6','update_item','01a2305a-878f-73d9-87d6-6e2ca71c6870',NULL,NULL,NULL,NULL,NULL,NULL,NULL,1,'01a2305a-8848-711f-b0de-5db8007e767a',NULL,'{"properties":{"title":"charlie on the device"},"version":1}',1,NULL,NULL,'{"properties":{"title":"charlie"}}','refused','item_not_found','{"error":{"code":"item_not_found","message":"Item not found"}}',NULL,NULL,0,0,NULL,NULL,NULL,3,'2026-12-01T06:46:09.224Z','2026-12-01T06:46:09.279Z');
INSERT INTO queue VALUES(4,'01a2305a-8892-7152-949f-30b1491328c3','update_item','01a2305a-87a1-71dc-a222-17fac4d51cc1',NULL,NULL,NULL,NULL,NULL,NULL,NULL,1,'01a2305a-8892-7152-949f-30b27ba1c7f2',NULL,'{"properties":{"title":"delta blocked"},"version":1}',1,NULL,NULL,'{"properties":{"title":"delta"}}','blocked','credential_refused','{"error":{"code":"unauthorized","message":"A valid credential is required."}}',NULL,NULL,0,0,NULL,NULL,NULL,4,'2026-12-01T06:46:09.298Z','2026-12-01T06:46:09.352Z');
INSERT INTO queue VALUES(5,'01a2305a-88df-7603-957d-325d35e12944','create_item','01a2305a-88df-7603-957d-325b3fbbb6b9',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,'01a2305a-88df-7603-957d-325ef638a78a',NULL,'{"type":"core.note","properties":{"body":"waiting body","title":"waiting"},"tier":"library","source_id":"waiting-key"}',0,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,0,NULL,NULL,NULL,NULL,'2026-12-01T06:46:09.375Z',NULL);
INSERT INTO queue VALUES(6,'01a2305a-88df-7603-957d-325fb6fdb29e','add_tag','01a2305a-88df-7603-957d-325b3fbbb6b9',NULL,NULL,NULL,'waiting-tag',NULL,NULL,NULL,NULL,'01a2305a-88df-7603-957d-3260de228ac3',NULL,'{"tags":["waiting-tag"]}',0,'["01a2305a-88df-7603-957d-325d35e12944"]','01a2305a-88df-7603-957d-325d35e12944',NULL,NULL,NULL,NULL,NULL,NULL,0,0,NULL,NULL,NULL,NULL,'2026-12-01T06:46:09.375Z',NULL);
INSERT INTO queue VALUES(7,'01a2305a-88f7-703d-834e-978b4e15984b','update_item','01a2305a-876c-7323-b1fe-c1e9ed037700',NULL,NULL,NULL,NULL,NULL,NULL,NULL,1,'01a2305a-88f7-703d-834e-978cb0146561',NULL,'{"properties":{"title":"alpha waiting"},"version":1}',0,NULL,NULL,'{"properties":{"title":"alpha"}}',NULL,NULL,NULL,NULL,NULL,0,0,NULL,NULL,NULL,NULL,'2026-12-01T06:46:09.399Z',NULL);
INSERT INTO queue VALUES(8,'01a2305a-890e-725e-b0ba-76a5d6b9dd99','add_tag','01a2305a-876c-7323-b1fe-c1e9ed037700',NULL,NULL,NULL,'waiting-tag',NULL,NULL,NULL,NULL,'01a2305a-890e-725e-b0ba-76a66edf492f',NULL,'{"tags":["waiting-tag"]}',0,NULL,'01a2305a-88f7-703d-834e-978b4e15984b',NULL,NULL,NULL,NULL,NULL,NULL,0,0,NULL,NULL,NULL,NULL,'2026-12-01T06:46:09.422Z',NULL);
INSERT INTO queue VALUES(9,'01a2305a-8927-72c2-a9fd-8bedb5e2ead3','create_edge','01a2305a-88df-7603-957d-325b3fbbb6b9','01a2305a-876c-7323-b1fe-c1e9ed037700','01a2305a-8927-72c2-a9fd-8bec01c7f871',NULL,NULL,NULL,NULL,NULL,NULL,'01a2305a-8927-72c2-a9fd-8beef00a6312',NULL,'{"id":"01a2305a-8927-72c2-a9fd-8bec01c7f871","from_id":"01a2305a-88df-7603-957d-325b3fbbb6b9","to_id":"01a2305a-876c-7323-b1fe-c1e9ed037700","edge_type":"about","properties":{}}',0,'["01a2305a-88df-7603-957d-325d35e12944"]',NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,0,NULL,NULL,NULL,NULL,'2026-12-01T06:46:09.447Z',NULL);
INSERT INTO queue VALUES(10,'01a2305a-8944-725e-bc8c-2de50c5c7f4a','delete_item','01a2305a-876c-7323-b1fe-c1e9ed037700',NULL,NULL,NULL,NULL,NULL,NULL,NULL,1,'01a2305a-8944-725e-bc8c-2de6e83a2d38',NULL,'{"version":1}',0,NULL,'01a2305a-890e-725e-b0ba-76a5d6b9dd99','{"id":"01a2305a-876c-7323-b1fe-c1e9ed037700","type":"core.note","properties":{"body":"alpha body","title":"alpha waiting"},"state":"active","tier":"library","version":1,"schema_version":0,"source":"store-fixture","source_id":null,"occurred_at":"2026-12-01T06:46:09.004Z","created_at":"2026-12-01T06:46:09.004Z","updated_at":"2026-12-01T06:46:09.004Z","capture_latitude":null,"capture_longitude":null,"trashed_at":null,"read_only":false,"tags":["waiting-tag"]}',NULL,NULL,NULL,NULL,NULL,0,0,NULL,NULL,NULL,NULL,'2026-12-01T06:46:09.476Z',NULL);
CREATE TABLE folder_files (
  path TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  identity TEXT,
  content_hash TEXT NOT NULL,
  presentation TEXT,
  -- A file item's blob, as its item named it when the file was last written
  -- or sent: `content_hash` is no blob hash, and once the file is gone only
  -- this tells whether another device changed its bytes. Null for a document.
  blob TEXT,
  written_hash TEXT,
  links TEXT NOT NULL,
  edge_lines TEXT NOT NULL,
  edit_line INTEGER,
  held TEXT,
  own TEXT,
  writes TEXT NOT NULL DEFAULT '{}',
  seen_at TEXT NOT NULL,
  -- The file items the body's embeds named, apart from `links`, since only
  -- an embed new to the body attaches its file. Null where never recorded.
  embeds TEXT
) WITHOUT ROWID;
CREATE TABLE folder_stats (
  path TEXT PRIMARY KEY,
  stat TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE folder_unheld (
  path TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  content_hash TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE folder_journal (
  path TEXT NOT NULL,
  item_id TEXT NOT NULL,
  missing_since TEXT NOT NULL,
  -- Why a sweep kept the file's binding: `arriving`, until the folder the
  -- file moved to takes it, `unsure`, with `reason`, held until the person
  -- settles it, or `carried`, while the file at `reason`, which the scan holds or
  -- skips, carries its identity or its item's ID. A pull writes no file over
  -- any of them.
  kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
  reason TEXT,
  -- The missing file's identity and bytes, as its binding last recorded
  -- them, which a later look for it reads once the binding is gone.
  identity TEXT,
  content_hash TEXT,
  -- The directories an `unsure` row still waits on. NULL means the hold
  -- predates this record and cannot be released by forgetting a directory.
  waits_on TEXT,
  PRIMARY KEY (path, item_id)
) WITHOUT ROWID;
CREATE TABLE body_names (
  item_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('link', 'embed')),
  -- As the body carries it: a link's text inside `[[ ]]`, or a whole embed.
  text TEXT NOT NULL,
  state TEXT NOT NULL CHECK (
    state IN ('resolved', 'pending', 'missing', 'ambiguous', 'unanswered', 'refused')
  ),
  other_id TEXT,
  reason TEXT,
  -- How many items the copy held that the name names when the server last
  -- answered it, so it is asked again only once that changes.
  held INTEGER,
  -- The write that left the body carrying it, which an edge made from it
  -- waits on while it is unanswered; none for a body written elsewhere.
  write_id TEXT,
  PRIMARY KEY (item_id, kind, text)
) WITHOUT ROWID;
CREATE TABLE body_edges (
  write_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('link', 'embed')),
  other_id TEXT NOT NULL,
  -- The body's write it was read from, whose answer says whether that body
  -- is the item's.
  body_write TEXT
) WITHOUT ROWID;
CREATE TABLE body_checks (
  write_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  body TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE body_pins (
  item_id TEXT PRIMARY KEY
) WITHOUT ROWID;
CREATE TABLE attachment_bytes (
  hex TEXT PRIMARY KEY,
  miss TEXT
) WITHOUT ROWID;
CREATE TABLE copy_changes (
  item_id TEXT PRIMARY KEY,
  seq INTEGER NOT NULL
) WITHOUT ROWID;
INSERT INTO copy_changes VALUES('',98);
INSERT INTO copy_changes VALUES('01a2305a-87ed-7052-92a4-2ca027f66752',113);
INSERT INTO copy_changes VALUES('01a2305a-877d-76f7-865e-b1ffee3ea9b5',117);
INSERT INTO copy_changes VALUES('01a2305a-878f-73d9-87d6-6e2ca71c6870',120);
INSERT INTO copy_changes VALUES('01a2305a-87a1-71dc-a222-17fac4d51cc1',125);
INSERT INTO copy_changes VALUES('01a2305a-88df-7603-957d-325b3fbbb6b9',136);
INSERT INTO copy_changes VALUES('01a2305a-876c-7323-b1fe-c1e9ed037700',139);
CREATE TABLE edge_changes (
  edge_id TEXT PRIMARY KEY,
  seq INTEGER NOT NULL
) WITHOUT ROWID;
INSERT INTO edge_changes VALUES('01a2305a-8927-72c2-a9fd-8bec01c7f871',1);
CREATE TRIGGER item_tables_change_insert AFTER INSERT ON item_tables BEGIN
  INSERT INTO table_changes (item_id, name, seq)
    VALUES (NEW.item_id, NEW.name, (SELECT coalesce(max(seq), 0) + 1 FROM table_changes))
    ON CONFLICT (item_id, name) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER item_tables_change_update AFTER UPDATE ON item_tables
  WHEN OLD.state IS NOT NEW.state OR OLD.rows IS NOT NEW.rows
    OR OLD.bytes IS NOT NEW.bytes OR OLD.revision IS NOT NEW.revision BEGIN
  INSERT INTO table_changes (item_id, name, seq)
    VALUES (NEW.item_id, NEW.name, (SELECT coalesce(max(seq), 0) + 1 FROM table_changes))
    ON CONFLICT (item_id, name) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER item_tables_change_delete AFTER DELETE ON item_tables BEGIN
  INSERT INTO table_changes (item_id, name, seq)
    VALUES (OLD.item_id, OLD.name, (SELECT coalesce(max(seq), 0) + 1 FROM table_changes))
    ON CONFLICT (item_id, name) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER table_rows_refs_gone AFTER DELETE ON table_rows BEGIN
  DELETE FROM row_refs
   WHERE item_id = OLD.item_id AND name = OLD.name AND row_id = OLD.id;
END;
CREATE TRIGGER queue_rows_answered AFTER UPDATE ON queue
  WHEN NEW.kind = 'write_rows'
   AND (OLD.verdict IS NOT NEW.verdict OR OLD.idempotency_key IS NOT NEW.idempotency_key)
BEGIN
  INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
    SELECT item_id, name, id FROM rows_laid WHERE write_id = NEW.id;
END;
CREATE TRIGGER queue_rows_seen_answered AFTER UPDATE OF verdict, sent ON queue
  WHEN NEW.kind = 'write_rows' AND (OLD.verdict IS NOT NEW.verdict OR OLD.sent IS NOT NEW.sent)
BEGIN
  DELETE FROM rows_seen WHERE item_id = NEW.item_id AND name = NEW.row_table
    AND NOT EXISTS (
      SELECT 1 FROM queue q
       WHERE q.kind = 'write_rows' AND q.item_id = NEW.item_id AND q.row_table = NEW.row_table
         AND q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')));
  DELETE FROM rows_seen_beneath WHERE item_id = NEW.item_id AND name = NEW.row_table
    AND NOT EXISTS (
      SELECT 1 FROM rows_laid l JOIN queue q ON q.id = l.write_id
       WHERE l.item_id = rows_seen_beneath.item_id AND l.name = rows_seen_beneath.name
         AND l.id = rows_seen_beneath.id AND l.batch IS NULL
         AND q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')));
END;
CREATE TRIGGER queue_rows_seen_gone AFTER DELETE ON queue
  WHEN OLD.kind = 'write_rows'
BEGIN
  DELETE FROM rows_seen WHERE item_id = OLD.item_id AND name = OLD.row_table
    AND NOT EXISTS (
      SELECT 1 FROM queue q
       WHERE q.kind = 'write_rows' AND q.item_id = OLD.item_id AND q.row_table = OLD.row_table
         AND q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')));
  DELETE FROM rows_seen_beneath WHERE item_id = OLD.item_id AND name = OLD.row_table
    AND NOT EXISTS (
      SELECT 1 FROM rows_laid l JOIN queue q ON q.id = l.write_id
       WHERE l.item_id = rows_seen_beneath.item_id AND l.name = rows_seen_beneath.name
         AND l.id = rows_seen_beneath.id AND l.batch IS NULL
         AND q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')));
END;
CREATE TRIGGER queue_rows_gone AFTER DELETE ON queue
  WHEN OLD.kind = 'write_rows'
BEGIN
  INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
    SELECT item_id, name, id FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
  DELETE FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
END;
CREATE TRIGGER queue_batch_gone AFTER DELETE ON queue
  WHEN OLD.kind = 'write_rows'
BEGIN
  UPDATE queue SET batched_with = NULL WHERE batched_with = OLD.id;
END;
CREATE TRIGGER types_stamp_insert AFTER INSERT ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('types_stamp', hex(randomblob(16)))
    ON CONFLICT (key) DO UPDATE SET value = excluded.value;
END;
CREATE TRIGGER types_stamp_update AFTER UPDATE ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('types_stamp', hex(randomblob(16)))
    ON CONFLICT (key) DO UPDATE SET value = excluded.value;
END;
CREATE TRIGGER types_stamp_delete AFTER DELETE ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('types_stamp', hex(randomblob(16)))
    ON CONFLICT (key) DO UPDATE SET value = excluded.value;
END;
CREATE TRIGGER types_revise_insert AFTER INSERT ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER types_revise_update AFTER UPDATE ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER types_revise_delete AFTER DELETE ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edge_types_revise_insert AFTER INSERT ON edge_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edge_types_revise_update AFTER UPDATE ON edge_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edge_types_revise_delete AFTER DELETE ON edge_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER declared_types_revise_insert AFTER INSERT ON declared_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER declared_types_revise_update AFTER UPDATE ON declared_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER declared_types_revise_delete AFTER DELETE ON declared_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER items_revise_insert AFTER INSERT ON items BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER items_revise_update AFTER UPDATE ON items BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER items_revise_delete AFTER DELETE ON items BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edges_revise_insert AFTER INSERT ON edges BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edges_revise_update AFTER UPDATE ON edges BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edges_revise_delete AFTER DELETE ON edges BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edges_beneath_insert AFTER INSERT ON edges
  WHEN NEW.edge_type = 'parent-of'
   AND EXISTS (SELECT 1 FROM meta WHERE key = 'slice_query'
         AND CASE WHEN json_valid(value) THEN json_extract(value, '$.beneath') END IS NOT NULL)
BEGIN
  INSERT INTO meta (key, value) VALUES ('beneath_settle', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edges_beneath_update AFTER UPDATE ON edges
  WHEN (OLD.edge_type = 'parent-of' OR NEW.edge_type = 'parent-of')
   AND (OLD.from_id IS NOT NEW.from_id OR OLD.to_id IS NOT NEW.to_id
        OR OLD.edge_type IS NOT NEW.edge_type)
   AND EXISTS (SELECT 1 FROM meta WHERE key = 'slice_query'
         AND CASE WHEN json_valid(value) THEN json_extract(value, '$.beneath') END IS NOT NULL)
BEGIN
  INSERT INTO meta (key, value) VALUES ('beneath_settle', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER edges_beneath_delete AFTER DELETE ON edges
  WHEN OLD.edge_type = 'parent-of'
   AND EXISTS (SELECT 1 FROM meta WHERE key = 'slice_query'
         AND CASE WHEN json_valid(value) THEN json_extract(value, '$.beneath') END IS NOT NULL)
BEGIN
  INSERT INTO meta (key, value) VALUES ('beneath_settle', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER tags_revise_insert AFTER INSERT ON tags BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER tags_revise_update AFTER UPDATE ON tags BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER tags_revise_delete AFTER DELETE ON tags BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER pins_revise_insert AFTER INSERT ON pins BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER pins_revise_update AFTER UPDATE ON pins BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER pins_revise_delete AFTER DELETE ON pins BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER queue_revise_insert AFTER INSERT ON queue BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER queue_revise_update AFTER UPDATE ON queue BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER queue_revise_delete AFTER DELETE ON queue
  WHEN OLD.verdict IS NULL OR OLD.verdict IN ('blocked', 'dead') BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER types_change_insert AFTER INSERT ON types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER types_change_update AFTER UPDATE ON types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER types_change_delete AFTER DELETE ON types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edge_types_change_insert AFTER INSERT ON edge_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edge_types_change_update AFTER UPDATE ON edge_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edge_types_change_delete AFTER DELETE ON edge_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER declared_types_change_insert AFTER INSERT ON declared_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER declared_types_change_update AFTER UPDATE ON declared_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER declared_types_change_delete AFTER DELETE ON declared_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER items_change_insert AFTER INSERT ON items BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER items_change_update AFTER UPDATE ON items BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.id AS id UNION SELECT NEW.id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER items_change_delete AFTER DELETE ON items BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edges_change_insert AFTER INSERT ON edges BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.from_id AS id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edges_change_update AFTER UPDATE ON edges BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.from_id AS id UNION SELECT OLD.to_id UNION SELECT NEW.from_id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edges_change_delete AFTER DELETE ON edges BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.from_id AS id UNION SELECT OLD.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER tags_change_insert AFTER INSERT ON tags BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.item_id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER tags_change_update AFTER UPDATE ON tags BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT NEW.item_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER tags_change_delete AFTER DELETE ON tags BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER pins_change_insert AFTER INSERT ON pins BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.item_id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER pins_change_update AFTER UPDATE ON pins BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT NEW.item_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER pins_change_delete AFTER DELETE ON pins BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER queue_change_insert AFTER INSERT ON queue BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.item_id AS id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER queue_change_update AFTER UPDATE ON queue BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT OLD.to_id UNION SELECT NEW.item_id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER queue_change_delete AFTER DELETE ON queue
  WHEN OLD.verdict IS NULL OR OLD.verdict IN ('blocked', 'dead') BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT OLD.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edges_edge_change_insert AFTER INSERT ON edges BEGIN
  INSERT INTO edge_changes (edge_id, seq)
    VALUES (NEW.id, (SELECT coalesce(max(seq), 0) + 1 FROM edge_changes))
    ON CONFLICT (edge_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edges_edge_change_update AFTER UPDATE ON edges BEGIN
  INSERT INTO edge_changes (edge_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM edge_changes)
    FROM (SELECT OLD.id AS id UNION SELECT NEW.id) WHERE id IS NOT NULL
    ON CONFLICT (edge_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER edges_edge_change_delete AFTER DELETE ON edges BEGIN
  INSERT INTO edge_changes (edge_id, seq)
    VALUES (OLD.id, (SELECT coalesce(max(seq), 0) + 1 FROM edge_changes))
    ON CONFLICT (edge_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE INDEX items_type_created ON items (type, created_at);
CREATE INDEX items_type_updated ON items (type, updated_at);
CREATE INDEX items_type_occurred_at ON items (type, occurred_at);
CREATE INDEX items_created ON items (created_at, id);
CREATE INDEX items_state_created ON items (state, created_at, id);
CREATE INDEX items_tier ON items (tier);
CREATE INDEX items_read_only ON items (source, type, read_only);
CREATE INDEX edges_from ON edges (from_id, edge_type, to_id);
CREATE INDEX edges_to ON edges (to_id, edge_type);
CREATE INDEX tags_tag ON tags (tag);
CREATE INDEX answer_receipts_subject ON answer_receipts (subject, id);
CREATE INDEX answer_receipts_unseen ON answer_receipts (seen, answered_at);
CREATE INDEX answer_receipts_answered ON answer_receipts (answered_at);
CREATE INDEX row_receipts_batch ON row_receipts (batch);
CREATE INDEX row_receipts_row ON row_receipts (item_id, name, id);
CREATE INDEX row_receipts_unseen ON row_receipts (seen, answered_at);
CREATE INDEX row_receipts_answered ON row_receipts (answered_at);
CREATE INDEX item_tables_state ON item_tables (state);
CREATE INDEX table_changes_seq ON table_changes (seq);
CREATE INDEX row_refs_target ON row_refs (target);
CREATE INDEX rows_laid_row ON rows_laid (item_id, name, id);
CREATE INDEX rows_laid_batch ON rows_laid (batch) WHERE batch IS NOT NULL;
CREATE INDEX rows_seen_table ON rows_seen (item_id, name);
CREATE INDEX rows_seen_beneath_row ON rows_seen_beneath (item_id, name, id, seq);
CREATE INDEX queue_verdict_seq ON queue (verdict, seq);
CREATE INDEX queue_batched_with ON queue (batched_with);
CREATE INDEX queue_item ON queue (item_id);
CREATE INDEX queue_edge ON queue (edge_id);
CREATE INDEX queue_sent_seq ON queue (last_sent_seq);
CREATE INDEX folder_files_item ON folder_files (item_id);
CREATE INDEX copy_changes_seq ON copy_changes (seq);
CREATE INDEX edge_changes_seq ON edge_changes (seq);
PRAGMA writable_schema=OFF;
COMMIT;
PRAGMA user_version = 13;
