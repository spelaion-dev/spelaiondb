import { completeSql } from "../src/sqlCompletion.ts";
const functions = ["now","date_format","sum"].map((name)=>({name,anyCase:true}));
const catalog = { defaultSchema: "main", tables: [{schema:"main",name:"orders",columns:["id","total"],foreignKeys:[]}] };
for (const [e,q] of [["sqlserver","SELECT TOP 10 |"],["sqlserver","SELECT TOP (10) |"],["mysql","CREATE TABLE t (|"],["mysql","CREATE TABLE t (id int, dat|"],["postgres","CREATE INDEX i ON |"],["postgres","CREATE INDEX i ON orders (|"],["postgres","GRANT SELECT ON |"],["mysql","ALTER TABLE t ADD PRIMARY KEY (|"],["mysql","DROP TABLE a, |"],["mysql","CREATE TABLE t (d date DEFAULT (|"],["mysql","CREATE VIEW v AS SELECT |"],["mysql","INSERT INTO orders VALUES (1) ON DUPLICATE KEY UPDATE total = |"],["mysql","INSERT INTO orders VALUES (1) ON DUPLICATE KEY UPDATE |"],["postgres","INSERT INTO orders VALUES (1) ON CONFLICT (id) DO UPDATE SET total = |"],["mysql","INSERT INTO orders (|"]]) {
  const p=q.indexOf("|"); const o=completeSql(q.replace("|",""),p,catalog,e,"lower",true,undefined,functions)?.options??[];
  console.log(e.padEnd(9), q.padEnd(70), "fn:",o.filter(x=>x.type==="function").length,"cols:",o.filter(x=>x.type==="property").length,"tables:",o.filter(x=>x.type==="class").length,"kw:",o.filter(x=>x.type==="keyword").length);
}
