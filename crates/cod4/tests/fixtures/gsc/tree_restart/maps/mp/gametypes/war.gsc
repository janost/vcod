// vcod's world sector tree restart probe for mp_crash (docs/research/
// cod4-collision.md 3.4.1.5.1.1), run by tools/run_probe_cod4_gsc.sh: no
// client. Six spots beside static models, high in the open air, each six
// model-less script models open to damage on a diagonal, their numbers
// rising with x and y. One `radiusDamage` a frame per spot logs its
// `damage` notifies in the order they came. Then `map_restart( true )` (a
// `fast_restart`), and the restarted level runs the same spawns and blasts
// as round 2.
main()
{
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::cb;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::cb;
	level thread run();
}

cb() {}

target( name, at )
{
	t = spawn( "script_model", at );
	t.name = name;
	t setCanDamage( true );
	t.health = 100000;
	t thread watch();
	return t;
}

watch()
{
	self endon( "death" );
	for ( ;; )
	{
		self waittill( "damage", damage );
		logPrint( "PROBE tree " + level.round + " " + level.phase + " " + self.name + " " + self getEntityNumber() + " " + damage + "\n" );
	}
}

run()
{
	wait 0.05;
	level.round = 1;
	if ( getDvar( "probe_tree_round" ) == "1" )
		level.round = 2;
	setDvar( "probe_tree_round", "1" );
	mids = [];
	steps = [];
	mids[0] = ( 1199, -2869, 1500 );
	steps[0] = 24;
	mids[1] = ( 2809, 449, 1500 );
	steps[1] = 160;
	mids[2] = ( -1170.5, -264.5, 1500 );
	steps[2] = 160;
	mids[3] = ( 3998, 1444, 1500 );
	steps[3] = 160;
	mids[4] = ( -1491.6, -4192, 1500 );
	steps[4] = 160;
	mids[5] = ( 2661.1, 1260.2, 1500 );
	steps[5] = 160;
	for ( i = 0; i < mids.size; i++ )
		for ( k = 0; k < 6; k++ )
		{
			d = ( k - 2.5 ) * steps[i];
			target( "k" + k, mids[i] + ( d, d, 0 ) );
		}
	wait 0.05;
	for ( i = 0; i < mids.size; i++ )
	{
		level.phase = i;
		radiusDamage( mids[i], 3 * steps[i] * 1.5, 200, 50 );
		wait 0.05;
	}
	if ( level.round == 1 )
	{
		logPrint( "PROBE tree 1 restart\n" );
		map_restart( true );
		return;
	}
	logPrint( "PROBE tree done\n" );
}

