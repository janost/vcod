// vcod's knife and round into a clone probe for mp_crash
// (docs/research/cod4-collision.md 3.4.1.8), run by tools/run_probe_cod4_gsc.sh
// with GDB_PY=tools/re/cod4_body_stance_gdb.py: the gdb script presses a test
// client's buttons from each `PROBE body press <client> <buttons>` line on and
// logs each melee contact's and each round leg's trace. Three test clients on
// the ground under the map's middle along x: the knifer 40 short of the
// victim, viewing 20 down along x with an M16, and a third 30 past the victim.
// The knifer swings at the living victim, at its clone just after it dies,
// and again once the clone's fresh bit has gone; then fires one round into a
// fresh clone. A row logs every damage the callback sees.
main()
{
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::onConnect;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::onDamage;
	level.callbackPlayerKilled = ::onKilled;
	level.bots = [];
	level.row = "none";
	precacheModel( "body_mp_usmc_assault" );
	precacheItem( "m16_mp" );
	level thread run();
}

cb() {}

onConnect()
{
	level.bots[level.bots.size] = self;
}

onDamage( eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc, psOffsetTime )
{
	logPrint( "PROBE clone damage " + level.row + " " + who( self ) + " " + iDamage + " " + sMeansOfDeath + " " + sHitLoc + " " + iDFlags + "\n" );
}

onKilled( eInflictor, attacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc, psOffsetTime, deathAnimDuration )
{
	level.body = self clonePlayer( deathAnimDuration );
	level.deathAnim = deathAnimDuration;
	self.sessionstate = "dead";
	logPrint( "PROBE clone killed " + who( self ) + " " + level.body getEntityNumber() + " " + deathAnimDuration + "\n" );
}

who( e )
{
	if ( e == level.knifer )
		return "knifer";
	if ( e == level.victim )
		return "victim";
	if ( e == level.behind )
		return "behind";
	return "other";
}

vecStr( v )
{
	return v[0] + " " + v[1] + " " + v[2];
}

spawnBot( bot, at, angles )
{
	bot.sessionteam = "allies";
	bot.sessionstate = "playing";
	bot spawn( at, angles );
	bot.maxhealth = 100;
	bot.health = 100;
	bot setModel( "body_mp_usmc_assault" );
}

press( buttons, secs )
{
	logPrint( "PROBE body press " + level.knifer getEntityNumber() + " " + buttons + "\n" );
	wait secs;
	logPrint( "PROBE body press " + level.knifer getEntityNumber() + " 0\n" );
}

// The test clients drift off their spawns in the first two seconds even
// with every cmd held still: each row puts them back.
place()
{
	level.knifer setOrigin( level.base - ( 40, 0, 0 ) );
	level.knifer setPlayerAngles( ( 20, 0, 0 ) );
	level.behind setOrigin( level.base + ( 40, 0, 0 ) );
}

swing( row )
{
	level.row = row;
	logPrint( "PROBE clone row " + row + "\n" );
	press( 4, 0.1 );
	wait 1;
}

killVictim()
{
	place();
	spawnBot( level.victim, level.base, ( 0, 180, 0 ) );
	wait 0.5;
	level.victim suicide();
	logPrint( "PROBE clone corpse " + vecStr( level.body.origin ) + "\n" );
}

watch()
{
	for ( ;; )
	{
		logPrint( "PROBE clone at " + vecStr( level.knifer.origin ) + " " + vecStr( level.knifer getPlayerAngles() ) + " " + vecStr( level.victim.origin ) + " " + vecStr( level.behind.origin ) + "\n" );
		wait 0.25;
	}
}

run()
{
	wait 0.05;
	top = ( 429, 126, 1540 );
	g = bulletTrace( top, top - ( 0, 0, 4000 ), 0, undefined );
	level.base = g["position"];
	logPrint( "PROBE clone ground " + vecStr( level.base ) + "\n" );
	// Holds every test client's cmd still from here on (the gdb script).
	logPrint( "PROBE body stance stand\n" );
	// A test client too soon after the map load is refused ("reconnect
	// rejected : too soon"): try once a second.
	while ( level.bots.size < 3 )
	{
		addTestClient();
		wait 1;
	}
	wait 0.5;
	level.knifer = level.bots[0];
	level.victim = level.bots[1];
	level.behind = level.bots[2];
	logPrint( "PROBE clone clients " + level.knifer getEntityNumber() + " " + level.victim getEntityNumber() + " " + level.behind getEntityNumber() + "\n" );
	spawnBot( level.knifer, level.base - ( 40, 0, 0 ), ( 20, 0, 0 ) );
	level.knifer giveWeapon( "m16_mp" );
	level.knifer giveMaxAmmo( "m16_mp" );
	level.knifer setSpawnWeapon( "m16_mp" );
	spawnBot( level.behind, level.base + ( 40, 0, 0 ), ( 0, 180, 0 ) );
	spawnBot( level.victim, level.base, ( 0, 180, 0 ) );
	level thread watch();
	wait 2;
	logPrint( "PROBE clone knifer " + vecStr( level.knifer.origin ) + " " + vecStr( level.knifer getPlayerAngles() ) + " " + level.knifer getCurrentWeapon() + "\n" );

	place();
	wait 0.5;
	swing( "alive" );

	killVictim();
	wait 0.05;
	swing( "fresh" );
	logPrint( "PROBE clone corpse " + vecStr( level.body.origin ) + "\n" );
	wait level.deathAnim / 1000;
	swing( "stale" );

	killVictim();
	wait 0.05;
	level.row = "round";
	logPrint( "PROBE clone row round\n" );
	press( 1, 0.05 );
	wait 1;
	logPrint( "PROBE clone done\n" );
}
