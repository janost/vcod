// C4-85 probe for mp_crash: three script_origins and a script_model loop a
// sound beside the first player; then one origin is deleted, the model is
// hidden and rises 512 units looping on, one origin stops its loop, and the
// fourth entity loops on. The player also gets a reverb and channel volumes.
main()
{
	precacheShellShock( "flashbang" );
	level thread c85_probe();
}

c85_loop( origin, alias )
{
	e = spawn( "script_origin", origin );
	e playLoopSound( alias );
	return e;
}

c85_probe()
{
	for ( ;; )
	{
		if ( isDefined( level.players ) && level.players.size > 0 && level.players[0].sessionstate == "playing" )
			break;
		wait 0.05;
	}
	p = level.players[0];
	wait 1;
	p setChannelVolumes( "snd_channelvolprio_holdbreath", "nosuch" );
	freed = c85_loop( p.origin + ( 200, 0, 40 ), "mp_cobra_helicopter" );
	hidden = spawn( "script_model", p.origin + ( 0, 200, 40 ) );
	hidden setModel( p.model );
	hidden playLoopSound( "mp_hind_helicopter" );
	stopped = c85_loop( p.origin + ( -200, 0, 40 ), "veh_mig29_dist_loop" );
	kept = c85_loop( p.origin + ( 0, -200, 40 ), "cobra_helicopter_dying_loop" );
	wait 3;
	p setReverb( "snd_enveffectsprio_level", "hall", 1, 0.3 );
	p setChannelVolumes( "snd_channelvolprio_pain", "flashbang" );
	freed delete();
	wait 2;
	hidden hide();
	hidden moveTo( hidden.origin + ( 0, 0, 512 ), 1 );
	wait 2;
	stopped stopLoopSound();
}
