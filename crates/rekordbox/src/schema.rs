//! Layout of the rekordbox 6/7 `master.db` tables TwoLibrary reads, as found
//! in the MIT-licensed pyrekordbox test database (rekordbox 6.6.2). Used to
//! validate a library before reading and to build synthetic test databases.
//! The live rekordbox 7 layout is checked at runtime; column names are facts,
//! semantics beyond those documented in `docs/COMPATIBILITY.md` are not
//! assumed.

const STATS: &str = r#""UUID" VARCHAR(255) DEFAULT NULL, "rb_data_status" INTEGER DEFAULT 0, "rb_local_data_status" INTEGER DEFAULT 0, "rb_local_deleted" TINYINT(1) DEFAULT 0, "rb_local_synced" TINYINT(1) DEFAULT 0, "usn" BIGINT DEFAULT NULL, "rb_local_usn" BIGINT DEFAULT NULL, "created_at" DATETIME NOT NULL, "updated_at" DATETIME NOT NULL"#;

pub fn ddl() -> String {
    format!(
        r#"
CREATE TABLE "agentRegistry" ("registry_id" VARCHAR(255), "id_1" VARCHAR(255) DEFAULT NULL, "id_2" VARCHAR(255) DEFAULT NULL, "int_1" BIGINT DEFAULT NULL, "int_2" BIGINT DEFAULT NULL, "str_1" VARCHAR(255) DEFAULT NULL, "str_2" VARCHAR(255) DEFAULT NULL, "date_1" DATETIME DEFAULT NULL, "date_2" DATETIME DEFAULT NULL, "text_1" TEXT DEFAULT NULL, "text_2" TEXT DEFAULT NULL, "created_at" DATETIME NOT NULL, "updated_at" DATETIME NOT NULL, PRIMARY KEY("registry_id"));
CREATE TABLE "djmdProperty" ("DBID" VARCHAR(255), "DBVersion" VARCHAR(255) DEFAULT NULL, "BaseDBDrive" VARCHAR(255) DEFAULT NULL, "CurrentDBDrive" VARCHAR(255) DEFAULT NULL, "DeviceID" VARCHAR(255) DEFAULT NULL, "Reserved1" TEXT DEFAULT NULL, "Reserved2" TEXT DEFAULT NULL, "Reserved3" TEXT DEFAULT NULL, "Reserved4" TEXT DEFAULT NULL, "Reserved5" TEXT DEFAULT NULL, "created_at" DATETIME NOT NULL, "updated_at" DATETIME NOT NULL, PRIMARY KEY("DBID"));
CREATE TABLE "djmdArtist" ("ID" VARCHAR(255), "Name" VARCHAR(255) DEFAULT NULL, "SearchStr" VARCHAR(255) DEFAULT NULL, {STATS}, PRIMARY KEY("ID"));
CREATE TABLE "djmdAlbum" ("ID" VARCHAR(255), "Name" VARCHAR(255) DEFAULT NULL, "AlbumArtistID" VARCHAR(255) DEFAULT NULL, "ImagePath" VARCHAR(255) DEFAULT NULL, "Compilation" INTEGER DEFAULT NULL, "SearchStr" VARCHAR(255) DEFAULT NULL, {STATS}, PRIMARY KEY("ID"));
CREATE TABLE "djmdContent" ("ID" VARCHAR(255), "FolderPath" VARCHAR(255) DEFAULT NULL, "FileNameL" VARCHAR(255) DEFAULT NULL, "FileNameS" VARCHAR(255) DEFAULT NULL, "Title" VARCHAR(255) DEFAULT NULL, "ArtistID" VARCHAR(255) DEFAULT NULL, "AlbumID" VARCHAR(255) DEFAULT NULL, "GenreID" VARCHAR(255) DEFAULT NULL, "BPM" INTEGER DEFAULT NULL, "Length" INTEGER DEFAULT NULL, "TrackNo" INTEGER DEFAULT NULL, "BitRate" INTEGER DEFAULT NULL, "BitDepth" INTEGER DEFAULT NULL, "Commnt" TEXT DEFAULT NULL, "FileType" INTEGER DEFAULT NULL, "Rating" INTEGER DEFAULT NULL, "ReleaseYear" INTEGER DEFAULT NULL, "RemixerID" VARCHAR(255) DEFAULT NULL, "LabelID" VARCHAR(255) DEFAULT NULL, "OrgArtistID" VARCHAR(255) DEFAULT NULL, "KeyID" VARCHAR(255) DEFAULT NULL, "StockDate" VARCHAR(255) DEFAULT NULL, "ColorID" VARCHAR(255) DEFAULT NULL, "DJPlayCount" INTEGER DEFAULT NULL, "ImagePath" VARCHAR(255) DEFAULT NULL, "MasterDBID" VARCHAR(255) DEFAULT NULL, "MasterSongID" VARCHAR(255) DEFAULT NULL, "AnalysisDataPath" VARCHAR(255) DEFAULT NULL, "SearchStr" VARCHAR(255) DEFAULT NULL, "FileSize" INTEGER DEFAULT NULL, "DiscNo" INTEGER DEFAULT NULL, "ComposerID" VARCHAR(255) DEFAULT NULL, "Subtitle" VARCHAR(255) DEFAULT NULL, "SampleRate" INTEGER DEFAULT NULL, "DisableQuantize" INTEGER DEFAULT NULL, "Analysed" INTEGER DEFAULT NULL, "ReleaseDate" VARCHAR(255) DEFAULT NULL, "DateCreated" VARCHAR(255) DEFAULT NULL, "ContentLink" INTEGER DEFAULT NULL, "Tag" VARCHAR(255) DEFAULT NULL, "ModifiedByRBM" VARCHAR(255) DEFAULT NULL, "HotCueAutoLoad" VARCHAR(255) DEFAULT NULL, "DeliveryControl" VARCHAR(255) DEFAULT NULL, "DeliveryComment" VARCHAR(255) DEFAULT NULL, "CueUpdated" VARCHAR(255) DEFAULT NULL, "AnalysisUpdated" VARCHAR(255) DEFAULT NULL, "TrackInfoUpdated" VARCHAR(255) DEFAULT NULL, "Lyricist" VARCHAR(255) DEFAULT NULL, "ISRC" VARCHAR(255) DEFAULT NULL, "SamplerTrackInfo" INTEGER DEFAULT NULL, "SamplerPlayOffset" INTEGER DEFAULT NULL, "SamplerGain" FLOAT DEFAULT NULL, "VideoAssociate" VARCHAR(255) DEFAULT NULL, "LyricStatus" INTEGER DEFAULT NULL, "ServiceID" INTEGER DEFAULT NULL, "OrgFolderPath" VARCHAR(255) DEFAULT NULL, "Reserved1" TEXT DEFAULT NULL, "Reserved2" TEXT DEFAULT NULL, "Reserved3" TEXT DEFAULT NULL, "Reserved4" TEXT DEFAULT NULL, "ExtInfo" TEXT DEFAULT NULL, "rb_file_id" VARCHAR(255) DEFAULT NULL, "DeviceID" VARCHAR(255) DEFAULT NULL, "rb_LocalFolderPath" VARCHAR(255) DEFAULT NULL, "SrcID" VARCHAR(255) DEFAULT NULL, "SrcTitle" VARCHAR(255) DEFAULT NULL, "SrcArtistName" VARCHAR(255) DEFAULT NULL, "SrcAlbumName" VARCHAR(255) DEFAULT NULL, "SrcLength" INTEGER DEFAULT NULL, {STATS}, PRIMARY KEY("ID"));
CREATE TABLE "djmdCue" ("ID" VARCHAR(255), "ContentID" VARCHAR(255) DEFAULT NULL, "InMsec" INTEGER DEFAULT NULL, "InFrame" INTEGER DEFAULT NULL, "InMpegFrame" INTEGER DEFAULT NULL, "InMpegAbs" INTEGER DEFAULT NULL, "OutMsec" INTEGER DEFAULT NULL, "OutFrame" INTEGER DEFAULT NULL, "OutMpegFrame" INTEGER DEFAULT NULL, "OutMpegAbs" INTEGER DEFAULT NULL, "Kind" INTEGER DEFAULT NULL, "Color" INTEGER DEFAULT NULL, "ColorTableIndex" INTEGER DEFAULT NULL, "ActiveLoop" INTEGER DEFAULT NULL, "Comment" VARCHAR(255) DEFAULT NULL, "BeatLoopSize" INTEGER DEFAULT NULL, "CueMicrosec" INTEGER DEFAULT NULL, "InPointSeekInfo" VARCHAR(255) DEFAULT NULL, "OutPointSeekInfo" VARCHAR(255) DEFAULT NULL, "ContentUUID" VARCHAR(255) DEFAULT NULL, {STATS}, PRIMARY KEY("ID"));
CREATE TABLE "djmdPlaylist" ("ID" VARCHAR(255), "Seq" INTEGER DEFAULT NULL, "Name" VARCHAR(255) DEFAULT NULL, "ImagePath" VARCHAR(255) DEFAULT NULL, "Attribute" INTEGER DEFAULT NULL, "ParentID" VARCHAR(255) DEFAULT NULL, "SmartList" TEXT DEFAULT NULL, {STATS}, PRIMARY KEY("ID"));
CREATE TABLE "djmdSongPlaylist" ("ID" VARCHAR(255), "PlaylistID" VARCHAR(255) DEFAULT NULL, "ContentID" VARCHAR(255) DEFAULT NULL, "TrackNo" INTEGER DEFAULT NULL, {STATS}, PRIMARY KEY("ID"));
"#
    )
}

/// Columns the reader depends on.
pub const REQUIRED: &[(&str, &[&str])] = &[
    (
        "djmdContent",
        &[
            "ID",
            "FolderPath",
            "Title",
            "ArtistID",
            "AlbumID",
            "Length",
            "FileSize",
            "AnalysisDataPath",
            "UUID",
            "rb_local_deleted",
        ],
    ),
    (
        "djmdCue",
        &[
            "ID",
            "ContentID",
            "InMsec",
            "OutMsec",
            "Kind",
            "Color",
            "ColorTableIndex",
            "ActiveLoop",
            "Comment",
            "BeatLoopSize",
            "CueMicrosec",
            "ContentUUID",
            "rb_local_deleted",
        ],
    ),
    (
        "djmdPlaylist",
        &[
            "ID",
            "Seq",
            "Name",
            "Attribute",
            "ParentID",
            "rb_local_deleted",
        ],
    ),
    (
        "djmdSongPlaylist",
        &[
            "ID",
            "PlaylistID",
            "ContentID",
            "TrackNo",
            "rb_local_deleted",
        ],
    ),
    ("djmdArtist", &["ID", "Name"]),
    ("djmdAlbum", &["ID", "Name"]),
];
