// vcod's night vision probe for mp_crash (docs/research/cod4-combat.md
// 10.2.3.1), loaded over the map's own effects script under an fs_game:
// retail reads a mod's scripts first. Every class carries night vision in
// action slot 1 (_class.gsc), so the loadout stays; each player prints the
// time of each night_vision_on and night_vision_off notify.
main()
{
	level thread nv_connect();
}

nv_connect()
{
	for ( ;; )
	{
		level waittill( "connected", player );
		player thread nv_watch( "night_vision_on" );
		player thread nv_watch( "night_vision_off" );
	}
}

nv_watch( note )
{
	self endon( "disconnect" );
	for ( ;; )
	{
		self waittill( note );
		self iPrintLn( "PROBE " + getTime() + " " + note );
	}
}
