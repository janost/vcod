// vcod's sprint notify probe for mp_crash (docs/research/cod4-pmove.md 11.1),
// loaded over the map's own effects script under an fs_game. Each
// connected player's `sprint_begin` and `sprint_end` print a line with
// getTime() and the player's number, to every client and to games_mp.log.
// No random draw.
main()
{
	level thread sn_connect();
}

sn_connect()
{
	for ( ;; )
	{
		level waittill( "connected", player );
		player thread sn_watch( "sprint_begin" );
		player thread sn_watch( "sprint_end" );
	}
}

sn_watch( name )
{
	self endon( "disconnect" );
	for ( ;; )
	{
		self waittill( name );
		line = "PROBE " + getTime() + " " + name + " " + self getEntityNumber();
		iPrintLn( line );
		logPrint( line + "\n" );
	}
}
