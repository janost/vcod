// A script's setDvar of a serverinfo or systeminfo dvar, and its
// makeDvarServerInfo, mid-level against getstatus, the console's serverinfo
// and systeminfo and a client's configstrings (cod4-handshake.md 2.1). An
// rcon `set probe_case <case>` makes the running script do one call within a
// frame and log it:
//   p     setDvar( "zz_probe_plain", "1" )
//   pi    setDvar( "zz_probe_plain", "1", true ), the value unchanged
//   dcc   setDvar( "sv_disableClientConsole", "1" ), flag 4
//   ni    setDvar( "zz_probe_new", "1", true ), a dvar no one made yet
//   n0    setDvar( "zz_probe_new", "0", true )
//   vo    setDvar( "sv_voice", "1" ), flags 4 and 8
//   mi    makeDvarServerInfo( "zz_probe_mirror", "5" ), a dvar no one made yet
//   mp    makeDvarServerInfo( "zz_probe_plain" ), the value kept
//   mv    setDvar( "zz_probe_mirror", "6" )
//   ma    makeDvarServerInfo( "aa_probe_mirror", "7" ), sorts first, made late
//   m7    setDvar( "zz_probe_mirror", "7" )
//   mf    makeDvarServerInfo( "aa_probe_flash", "flashbang" ), a constant
//         configstring's text as the value
//   mn    makeDvarServerInfo( "aa_probe_name", "friction" ), a mirror name's
//   m8    setDvar( "zz_probe_mirror", "8" )
//   n1    setDvar( "zz_probe_new", "1" )
//   dc0   setDvar( "sv_disableClientConsole", "0" )
//   DEVELOPER=0 COD4_HOME=<fresh abs path, no +> RCON='<the made by line's>' \
//   CLIENT='<cod4_probe> 127.0.0.1:$PORT <out> --secs <n>' PROBE_UNTIL='PROBE done' \
//   tools/run_probe_cod4_gsc.sh crates/cod4/tests/fixtures/gsc/serverinfo/maps/mp/gametypes/war.gsc
main()
{
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::cb;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::cb;
	level thread watch();
	level thread done();
}

cb() {}

done()
{
	wait 1;
	logPrint( "PROBE done\n" );
}

watch()
{
	for ( ;; )
	{
		wait 0.05;
		c = getDvar( "probe_case" );
		if ( c == "" )
			continue;
		setDvar( "probe_case", "" );
		if ( c == "p" )
			setDvar( "zz_probe_plain", "1" );
		else if ( c == "pi" )
			setDvar( "zz_probe_plain", "1", true );
		else if ( c == "dcc" )
			setDvar( "sv_disableClientConsole", "1" );
		else if ( c == "ni" )
			setDvar( "zz_probe_new", "1", true );
		else if ( c == "n0" )
			setDvar( "zz_probe_new", "0", true );
		else if ( c == "vo" )
			setDvar( "sv_voice", "1" );
		else if ( c == "mi" )
			makeDvarServerInfo( "zz_probe_mirror", "5" );
		else if ( c == "mp" )
			makeDvarServerInfo( "zz_probe_plain" );
		else if ( c == "mv" )
			setDvar( "zz_probe_mirror", "6" );
		else if ( c == "ma" )
			makeDvarServerInfo( "aa_probe_mirror", "7" );
		else if ( c == "m7" )
			setDvar( "zz_probe_mirror", "7" );
		else if ( c == "mf" )
			makeDvarServerInfo( "aa_probe_flash", "flashbang" );
		else if ( c == "mn" )
			makeDvarServerInfo( "aa_probe_name", "friction" );
		else if ( c == "m8" )
			setDvar( "zz_probe_mirror", "8" );
		else if ( c == "n1" )
			setDvar( "zz_probe_new", "1" );
		else if ( c == "dc0" )
			setDvar( "sv_disableClientConsole", "0" );
		logPrint( "PROBE case " + c + "\n" );
	}
}
