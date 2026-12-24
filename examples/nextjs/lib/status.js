import { GetObjectCommand, PutObjectCommand, S3Client } from "@aws-sdk/client-s3";
import pg from "pg";

const FILE = "visits.txt";
const TIMEOUT = 5000;

let pool;
function database() {
  pool ??= new pg.Pool({ connectionString: process.env.DATABASE_URL, max: 3, connectionTimeoutMillis: TIMEOUT });
  return pool;
}

let client;
function storage() {
  client ??= new S3Client({
    endpoint: process.env.S3_ENDPOINT,
    region: process.env.S3_REGION,
    forcePathStyle: true,
    credentials: {
      accessKeyId: process.env.S3_ACCESS_KEY_ID,
      secretAccessKey: process.env.S3_SECRET_ACCESS_KEY,
    },
  });
  return client;
}

async function check(configured, read) {
  if (!configured) return { state: "not set up" };
  const started = performance.now();
  try {
    const value = await read();
    return { state: "ok", value, ms: Math.round(performance.now() - started) };
  } catch (error) {
    console.error(error);
    return { state: "failed", error: error.name };
  }
}

async function visits() {
  await database().query("create table if not exists visits (id int primary key, count int not null)");
  const { rows } = await database().query("select count from visits where id = 1");
  return rows[0]?.count ?? 0;
}

async function file() {
  try {
    const object = await storage().send(new GetObjectCommand({ Bucket: process.env.S3_BUCKET, Key: FILE }), {
      abortSignal: AbortSignal.timeout(TIMEOUT),
    });
    return await object.Body.transformToString();
  } catch (error) {
    if (error.name === "NoSuchKey") return "";
    throw error;
  }
}

export async function status() {
  const [db, files] = await Promise.all([
    check(process.env.DATABASE_URL, visits),
    check(process.env.S3_ENDPOINT, file),
  ]);
  return { version: "1", node: process.version, now: new Date().toISOString(), database: db, files };
}

export async function visit() {
  if (process.env.DATABASE_URL) {
    await visits();
    await database().query(
      "insert into visits values (1, 1) on conflict (id) do update set count = visits.count + 1",
    );
  }
  if (process.env.S3_ENDPOINT) {
    const count = process.env.DATABASE_URL ? await visits() : 1;
    await storage().send(new PutObjectCommand({ Bucket: process.env.S3_BUCKET, Key: FILE, Body: String(count) }));
  }
  return status();
}
