// Windows Installer's own functions (msi.dll) for scripts/release-windows.ps1
// and scripts/windows-installer-test.ps1: embed the German transform, read a
// package's tables, and work out in memory what a package would do with given
// properties. Compiled by PowerShell's Add-Type (C# 5).
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class OcwMsi
{
    const string Msi = "msi.dll";
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiOpenDatabase(string path, IntPtr persist, out uint db);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiDatabaseOpenView(uint db, string sql, out uint view);
    [DllImport(Msi)] static extern uint MsiViewExecute(uint view, uint record);
    [DllImport(Msi)] static extern uint MsiViewFetch(uint view, out uint record);
    [DllImport(Msi)] static extern uint MsiViewClose(uint view);
    [DllImport(Msi)] static extern uint MsiCloseHandle(uint h);
    [DllImport(Msi)] static extern uint MsiCreateRecord(uint fields);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiRecordSetString(uint r, uint field, string s);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiRecordSetStream(uint r, uint field, string path);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiRecordGetString(uint r, uint field, StringBuilder s, ref uint n);
    [DllImport(Msi)] static extern uint MsiDatabaseCommit(uint db);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiDatabaseGenerateTransform(uint db, uint reference, string mst, int r1, int r2);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiCreateTransformSummaryInfo(uint db, uint reference, string mst, int errors, int validation);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiDatabaseApplyTransform(uint db, string mst, int errors);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiGetSummaryInformation(uint db, string path, uint updates, out uint info);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiSummaryInfoSetProperty(uint info, uint id, uint type, int i, IntPtr time, string s);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiSummaryInfoGetProperty(uint info, uint id, out uint type, out int i, IntPtr time, StringBuilder s, ref uint n);
    [DllImport(Msi)] static extern uint MsiSummaryInfoPersist(uint info);
    [DllImport(Msi)] static extern uint MsiSetInternalUI(uint level, IntPtr window);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiOpenPackageEx(string path, uint options, out uint session);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiDoAction(uint session, string action);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiGetProperty(uint session, string name, StringBuilder s, ref uint n);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiGetTargetPath(uint session, string folder, StringBuilder s, ref uint n);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiGetFeatureState(uint session, string feature, out int installed, out int action);
    [DllImport(Msi, CharSet = CharSet.Unicode)] static extern uint MsiEvaluateCondition(uint session, string condition);

    static void Ok(uint e, string what)
    {
        if (e != 0) throw new Exception(what + ": Windows Installer error " + e);
    }

    static uint Open(string path, int mode)
    {
        uint db;
        Ok(MsiOpenDatabase(path, new IntPtr(mode), out db), "open " + System.IO.Path.GetFileName(path));
        return db;
    }

    // Puts the difference from `english` to `german` into `english`, under the
    // name Windows Installer looks for (the display language's number).
    public static void Embed(string english, string german, string mst, string language)
    {
        uint en = Open(english, 1), de = Open(german, 0);
        try
        {
            Ok(MsiDatabaseGenerateTransform(de, en, mst, 0, 0), "make the transform");
            Ok(MsiCreateTransformSummaryInfo(de, en, mst, 0, 0), "the transform's summary");
            uint view, info, r = MsiCreateRecord(2);
            Ok(MsiDatabaseOpenView(en, "INSERT INTO `_Storages` (`Name`, `Data`) VALUES (?, ?)", out view), "storages");
            Ok(MsiRecordSetString(r, 1, language), "name");
            Ok(MsiRecordSetStream(r, 2, mst), "data");
            Ok(MsiViewExecute(view, r), "embed");
            MsiViewClose(view); MsiCloseHandle(view); MsiCloseHandle(r);
            Ok(MsiGetSummaryInformation(en, null, 1, out info), "summary");
            Ok(MsiSummaryInfoSetProperty(info, 7, 30, 0, IntPtr.Zero, "x64;1033," + language), "languages");
            Ok(MsiSummaryInfoPersist(info), "summary");
            MsiCloseHandle(info);
            Ok(MsiDatabaseCommit(en), "save");
        }
        finally { MsiCloseHandle(de); MsiCloseHandle(en); }
    }

    static void Run(uint db, string sql)
    {
        uint view;
        Ok(MsiDatabaseOpenView(db, sql, out view), sql);
        try { Ok(MsiViewExecute(view, 0), sql); }
        finally { MsiViewClose(view); MsiCloseHandle(view); }
    }

    static string Field(uint record, uint i)
    {
        uint n = 0;
        var s = new StringBuilder(1);
        MsiRecordGetString(record, i, s, ref n);
        s = new StringBuilder((int)n + 1); n++;
        MsiRecordGetString(record, i, s, ref n);
        return s.ToString();
    }

    // The rows of a query; `transform` (may be null: English): e.g. ":1031".
    public static string[][] Query(string path, string transform, string sql, int columns)
    {
        uint db = Open(path, 0), view, r;
        var rows = new List<string[]>();
        try
        {
            if (!String.IsNullOrEmpty(transform)) Ok(MsiDatabaseApplyTransform(db, transform, 0), "transform");
            Ok(MsiDatabaseOpenView(db, sql, out view), sql);
            Ok(MsiViewExecute(view, 0), sql);
            while (MsiViewFetch(view, out r) == 0)
            {
                var row = new string[columns];
                for (int i = 0; i < columns; i++) row[i] = Field(r, (uint)i + 1);
                rows.Add(row);
                MsiCloseHandle(r);
            }
            MsiViewClose(view); MsiCloseHandle(view);
        }
        finally { MsiCloseHandle(db); }
        return rows.ToArray();
    }

    public static string Summary(string path, uint id)
    {
        uint info, type, n = 512; int i;
        var s = new StringBuilder(512);
        Ok(MsiGetSummaryInformation(0, path, 0, out info), "summary");
        MsiSummaryInfoGetProperty(info, id, out type, out i, IntPtr.Zero, s, ref n);
        MsiCloseHandle(info);
        return type == 30 ? s.ToString() : i.ToString();
    }

    // What the package would do with these properties (NAME=VALUE), worked out
    // in memory: nothing is installed and the computer's state is ignored.
    // Runs the given standard and custom actions, then answers each question:
    //   feature:NAME  its planned state (2 absent, 3 local, -1 none)
    //   folder:NAME   its path        prop:NAME  a property
    //   if:CONDITION  1 or 0
    public static string[] Plan(string path, string[] properties, string[] actions, string[] questions)
    {
        uint session, db = Open(path, 1); // changed in memory, never saved
        MsiSetInternalUI(2, IntPtr.Zero); // none
        try
        {
            // Into the package's own table and not set later: as on a command
            // line, Windows has to know ALLUSERS when it works out the folders.
            foreach (var p in properties)
            {
                int eq = p.IndexOf('=');
                string name = p.Substring(0, eq), value = p.Substring(eq + 1);
                Run(db, "DELETE FROM `Property` WHERE `Property` = '" + name + "'");
                if (value != "") Run(db, "INSERT INTO `Property` (`Property`, `Value`) VALUES ('" + name + "', '" + value + "')");
            }
            Ok(MsiOpenPackageEx("#" + db, 1, out session), "open the package");
        }
        catch { MsiCloseHandle(db); throw; }
        try
        {
            foreach (var a in actions) Ok(MsiDoAction(session, a), "action " + a);
            var answers = new List<string>();
            foreach (var q in questions)
            {
                string name = q.Substring(q.IndexOf(':') + 1);
                uint n = 2048;
                var s = new StringBuilder(2048);
                if (q.StartsWith("feature:"))
                {
                    int was, will;
                    Ok(MsiGetFeatureState(session, name, out was, out will), q);
                    answers.Add(will.ToString());
                }
                else if (q.StartsWith("folder:")) { Ok(MsiGetTargetPath(session, name, s, ref n), q); answers.Add(s.ToString()); }
                else if (q.StartsWith("prop:")) { Ok(MsiGetProperty(session, name, s, ref n), q); answers.Add(s.ToString()); }
                else answers.Add(MsiEvaluateCondition(session, name).ToString());
            }
            return answers.ToArray();
        }
        finally { MsiCloseHandle(session); MsiCloseHandle(db); }
    }
}
