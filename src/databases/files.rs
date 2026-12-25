//! What's particular to file storage: RustFS, which speaks the S3 API, with
//! one bucket for production and one for previews.
//!
//! RustFS keeps everything in `/data/store`. A restore unpacks next to it,
//! and the container swaps the two when it starts, because RustFS must not
//! run meanwhile.

use super::{DatabaseSpec, Part};
use crate::models::Plan;

/// The same image as in `deploy/images/docker-compose.yml`, where Dependabot updates it.
pub const IMAGE: &str =
    "rustfs/rustfs:1.0.7@sha256:69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c";

/// How much production's bucket holds. A backup is one upload, and S3 takes
/// at most 5 GB at once.
pub fn room_mb(plan: Plan) -> i64 {
    match plan {
        Plan::Small => 1024,
        Plan::Medium => 2048,
        Plan::Large => 4096,
    }
}

const PREVIEW_ROOM_MB: i64 = 512;

/// Finishes a restore, wherever an earlier start may have stopped, and
/// becomes RustFS.
pub const START: &str = "\
set -e
cd /data
if [ -d new.ready ]; then
    rm -rf old
    [ ! -d store ] || mv store old
    mv new.ready store
fi
rm -rf old
mkdir -p store
exec /usr/bin/rustfs /data/store
";

pub const READY: [&str; 4] = [
    "curl",
    "-fsS",
    "--max-time=5",
    "http://127.0.0.1:9000/health/ready",
];

pub fn env(root_password: &str) -> Vec<String> {
    vec![
        "RUSTFS_ACCESS_KEY=root".into(),
        format!("RUSTFS_SECRET_KEY={root_password}"),
        "RUSTFS_ADDRESS=:9000".into(),
        "RUSTFS_CONSOLE_ENABLE=false".into(),
        // To Docker's log.
        "RUSTFS_OBS_LOG_DIRECTORY=".into(),
        "RUSTFS_OBS_LOGGER_LEVEL=error".into(),
    ]
}

/// Creates each part's bucket and user unless they're there, and sets the
/// passwords and limits. A user gets at the objects in its own bucket, and at
/// nothing else.
pub fn setup_script(database: &DatabaseSpec) -> String {
    let mut script = String::from(
        "set -e\n\
         export RC_CONFIG_DIR=/tmp/rc\n\
         export RC_HOST_s=\"http://root:$RUSTFS_SECRET_KEY@127.0.0.1:9000\"\n",
    );
    for (part, password, room_mb) in [
        (Part::App, &database.password, database.files_mb),
        (Part::Preview, &database.preview_password, PREVIEW_ROOM_MB),
    ] {
        let name = part.name();
        let policy = serde_json::json!({
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Effect": "Allow",
                    "Action": ["s3:ListBucket", "s3:GetBucketLocation", "s3:ListBucketMultipartUploads"],
                    "Resource": [format!("arn:aws:s3:::{name}")],
                },
                {
                    "Effect": "Allow",
                    "Action": ["s3:GetObject", "s3:PutObject", "s3:DeleteObject", "s3:AbortMultipartUpload", "s3:ListMultipartUploadParts"],
                    "Resource": [format!("arn:aws:s3:::{name}/*")],
                },
            ],
        });
        script.push_str(&format!(
            "rc bucket create s/{name} --ignore-existing\n\
             rc bucket quota set s/{name} {}\n\
             printf '%s' '{policy}' > /tmp/{name}.json\n\
             rc admin policy create s/ {name} /tmp/{name}.json\n\
             rc admin user add s/ {name} {password}\n\
             rc admin policy attach s/ {name} --user {name}\n",
            room_mb << 20
        ));
    }
    script
}

/// Writes the store to standard output. Files may come and go while it runs,
/// so it's packed from hard links, which take no room and hold still. Making
/// those can stumble over a file that's just being replaced, so it tries a
/// few times.
pub const DUMP: &str = "\
cd /data
for try in 1 2 3 4 5; do
    rm -rf snapshot
    if cp -al store snapshot 2>/tmp/snapshot.log; then
        rm -rf snapshot/.rustfs.sys/tmp
        tar -C snapshot -cf - . && code=0 || code=1
        rm -rf snapshot
        exit $code
    fi
    sleep 1
done
rm -rf snapshot
cat /tmp/snapshot.log >&2
exit 1
";

/// Unpacks standard input next to the store, for `START` to swap in.
pub const UNPACK: &str = "\
set -e
cd /data
rm -rf new new.ready
mkdir new
tar -C new -xf - || { rm -rf new; echo 'That is not a backup of files.' >&2; exit 1; }
[ -f new/.rustfs.sys/format.json ] || { rm -rf new; echo 'That is not a backup of files.' >&2; exit 1; }
mkdir -p new/.rustfs.sys/tmp
mv new new.ready
";

/// The store's size in KB.
pub const SIZE: &str = "du -sk /data/store | cut -f1";
