// vcod's spectator end frame probe for mp_crash
// (docs/research/cod4-collision.md 3.4.1.8.2.1), run by
// tools/run_probe_cod4_gsc.sh with GDB_PY=tools/re/cod4_body_stance_gdb.py,
// CLONE_ANIMS=1 and CLONE_TREE=1: whether ClientEndFrame animates a
// spectator's body. One test client dies three times and respawns each time
// a second later: first dead for 0.5 s and then a spectator as the stock
// spawnSpectator makes one (sessionstate, then spawn), then a spectator from
// the frame it dies in, then dead throughout. `PROBE clone tree <entity>`
// lines dump its tree.
main()
{
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::onConnect;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::onKilled;
	level.bots = [];
	precacheModel( "body_mp_usmc_assault" );
	level thread run();
}

cb() {}

onConnect()
{
	level.bots[level.bots.size] = self;
}

onKilled( eInflictor, attacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc, psOffsetTime, deathAnimDuration )
{
	self.sessionstate = "dead";
	logPrint( "PROBE clone killed " + deathAnimDuration + "\n" );
}

spawnBot( bot )
{
	bot.sessionteam = "allies";
	bot.sessionstate = "playing";
	bot spawn( level.base, ( 0, 180, 0 ) );
	bot.maxhealth = 100;
	bot.health = 100;
	bot setModel( "body_mp_usmc_assault" );
}

spectate( bot )
{
	bot.sessionstate = "spectator";
	bot spawn( level.base + ( 0, 0, 64 ), ( 0, 180, 0 ) );
}

tree( row )
{
	logPrint( "PROBE clone tree " + level.victim getEntityNumber() + " " + row + "\n" );
}

life( row, dead )
{
	logPrint( "PROBE clone row " + row + "\n" );
	level.victim suicide();
	if ( dead > 0 )
		wait dead;
	if ( row != "dead" )
	{
		spectate( level.victim );
		tree( row + " spectator" );
		wait 0.5;
		tree( row + " spectator" );
		wait 0.5;
	}
	else
		wait 1;
	tree( row + " before" );
	spawnBot( level.victim );
	wait 1;
	tree( row + " after" );
}

run()
{
	wait 0.05;
	top = ( 429, 126, 1540 );
	g = bulletTrace( top, top - ( 0, 0, 4000 ), 0, undefined );
	level.base = g["position"];
	logPrint( "PROBE clone ground " + level.base[0] + " " + level.base[1] + " " + level.base[2] + "\n" );
	// Holds every test client's cmd still from here on (the gdb script).
	logPrint( "PROBE body stance stand\n" );
	// A test client too soon after the map load is refused ("reconnect
	// rejected : too soon"): try once a second.
	while ( level.bots.size < 1 )
	{
		addTestClient();
		wait 1;
	}
	wait 0.5;
	level.victim = level.bots[0];
	spawnBot( level.victim );
	wait 2;
	life( "late", 0.5 );
	life( "early", 0 );
	life( "dead", 0.5 );
	logPrint( "PROBE clone done\n" );
}
